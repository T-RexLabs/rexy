import Accelerate
import Foundation
import NaturalLanguage

/// Native vectors are read locally. Do not retain an NL object across executors or send text for embedding.
struct WordVectors {
    let dimension: Int
    let vector: (String) -> [Float]?

    static func english() -> Self? {
        guard let embedding = NLEmbedding.wordEmbedding(for: .english) else { return nil }
        return Self(dimension: embedding.dimension) { word in
            embedding.vector(for: word)?.map(Float.init)
        }
    }

    func unit(_ word: String) -> [Float]? {
        guard word.allSatisfy(\.isLetter), let values = vector(word), values.count == dimension else { return nil }
        return Self.normalized(values)
    }

    static func normalized(_ values: [Float]) -> [Float]? {
        let length = sqrt(vDSP.sumOfSquares(values))
        guard length.isFinite, length > 0 else { return nil }
        return vDSP.divide(values, length)
    }
}

/// A bounded in-memory supplement to the complete keyword index. Each row is a unit vector.
/// The vocabulary identifies related terms. A pooled passage vector checks weaker associations.
struct SemanticIndex: Sendable {
    static let passageLimit = 8192

    struct Evidence: Sendable {
        let query: String
        let source: String
        let score: Float
    }

    private struct Row: Sendable {
        let passage: Int
        let terms: [Int]
    }

    private let dimension: Int
    private var vocabulary = [String]()
    private var words = [Float]()
    private var rows = [Row]()
    private var passages = [Float]()
    private(set) var limited = false

    init?(terms: [Set<String>], vectors: WordVectors?) throws {
        guard let vectors, (1...1024).contains(vectors.dimension) else { return nil }
        dimension = vectors.dimension
        var positions = [String: Int]()
        for (i, tokens) in terms.enumerated() {
            try Task.checkCancellation()
            guard i < Self.passageLimit else {
                limited = true
                break
            }
            var indices = [Int]()
            var sum = [Float](repeating: 0, count: dimension)
            for word in tokens.sorted() {
                if positions[word] == nil {
                    guard positions.count < 16384, vocabulary.count < 8192 else {
                        limited = true
                        continue
                    }
                    guard let values = vectors.unit(word) else {
                        positions[word] = -1
                        continue
                    }
                    positions[word] = vocabulary.count
                    vocabulary.append(word)
                    words += values
                }
                guard let position = positions[word], position >= 0 else { continue }
                indices.append(position)
                let offset = position * dimension
                vDSP.add(sum, words[offset..<(offset + dimension)], result: &sum)
            }
            guard let pooled = WordVectors.normalized(sum) else { continue }
            rows.append(Row(passage: i, terms: indices))
            passages += pooled
        }
        guard !rows.isEmpty else { return nil }
    }

    private func similarities(_ matrix: [Float], to query: [Float]) -> [Float] {
        let count = matrix.count / dimension
        var result = [Float](repeating: 0, count: count)
        vDSP_mmul(matrix, 1, query, 1, &result, 1, vDSP_Length(count), 1, vDSP_Length(dimension))
        return result
    }

    func related(to terms: Set<String>, vectors: WordVectors?) -> [Int: Evidence] {
        guard let vectors, dimension == vectors.dimension else { return [:] }
        let query = terms.sorted().prefix(24).compactMap { word in vectors.unit(word).map { (word, $0) } }
        guard !query.isEmpty else { return [:] }
        var sum = [Float](repeating: 0, count: dimension)
        var nearest = [Float](repeating: 0, count: vocabulary.count)
        var origin = [Int](repeating: 0, count: vocabulary.count)
        for (i, pair) in query.enumerated() {
            if Task.isCancelled { return [:] }
            vDSP.add(sum, pair.1, result: &sum)
            let scores = similarities(words, to: pair.1)
            for j in scores.indices where scores[j] >= 0.50 && scores[j] > nearest[j] {
                nearest[j] = scores[j]
                origin[j] = i
            }
        }
        guard let center = WordVectors.normalized(sum) else { return [:] }
        let context = similarities(passages, to: center)
        var result = [Int: Evidence]()
        for (r, row) in rows.enumerated() {
            if Task.isCancelled { return [:] }
            var best = -1
            var second: Float = 0
            for j in row.terms where nearest[j] > 0 && !terms.contains(vocabulary[j]) {
                if best == -1 {
                    best = j
                    continue
                }
                if nearest[j] > nearest[best] {
                    if origin[j] != origin[best] { second = nearest[best] }
                    best = j
                } else if origin[j] != origin[best] { second = max(second, nearest[j]) }
            }
            guard best >= 0 else { continue }
            let strength = nearest[best]
            // Avoid adding the nearest unrelated passage just because the collection is small.
            guard strength >= 0.70 || (strength >= 0.60 && second >= 0.50 && context[r] >= 0.60) else { continue }
            result[row.passage] = Evidence(query: query[origin[best]].0, source: vocabulary[best],
                                           score: strength * 0.7 + max(context[r], 0) * 0.3)
        }
        return result
    }
}
