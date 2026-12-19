"""Public API probes executed in a confined process against one source tree."""
import datetime as dt
import json
from pathlib import Path
import sys
import traceback


def raises(error, function, *args):
    try:
        function(*args)
    except error:
        return
    raise AssertionError(f"Expected {error.__name__}")


def iterators(key, regression):
    import more_itertools as m
    from more_itertools import recipes

    if regression:
        assert m.all_unique([1, 2]) and not m.all_unique("aba")
        assert list(m.chunked_even(range(4), 2)) == [[0, 1], [2, 3]]
        assert m.peekable("abcd")[::-1] == list("dcba")
        assert list(recipes.iter_index(iter("aba"), "a", 1)) == [2]
        assert m.numeric_range(0, 4, 2) == m.numeric_range(0, 3, 2)
        assert m.numeric_range(1) != m.numeric_range(2)
        if key == "stable-windows":
            assert list(recipes.running_max([1, 3, 2])) == [1, 3, 3]
            assert list(recipes.running_min([1, 3, 2])) == [1, 1, 1]
    elif key == "unique-key":
        class Fold:
            def __bool__(self):
                return False

            def __call__(self, value):
                return value.casefold()

        assert not m.all_unique(iter(["AZ", "az"]), key=Fold())
        assert m.all_unique(["AZ", "cx"], key=Fold())
    elif key == "chunk-size":
        for size in (-1, -3):
            raises(ValueError, lambda: list(m.chunked_even([1, 2], size)))
        assert list(m.chunked_even(iter([1, 2]), 0)) == []
    elif key == "stable-windows":
        class Reading(int):
            pass

        values = [Reading(2) for _ in range(4)]
        for function in (recipes.running_min, recipes.running_max):
            out = list(function(values, maxlen=2))
            assert len(out) == 4 and all(out[i] is values[j] for i, j in enumerate([0, 0, 1, 2]))
    elif key == "bounded-slice":
        for start, step in [(0, -1), (5, -2), (3, -1)]:
            source = iter(range(12))
            p = m.peekable(source)
            assert p[start::step] == list(range(12))[start::step]
            assert next(source) == start + 1 and next(p) == 0
        assert m.peekable("abcdef")[-2::-2] == list("eca")
    elif key == "iterator-bounds":
        data = list("abbabaa")
        for start, stop in [(-4, None), (1, -1), (-5, -2), (-10, 3)]:
            expected = list(recipes.iter_index(data, "a", start, stop))
            assert list(recipes.iter_index(iter(data), "a", start, stop)) == expected
        source = iter("abca")
        assert next(recipes.iter_index(source, "a")) == 0 and next(source) == "b"
    elif key == "large-range":
        for step in (3, -3):
            end = (sys.maxsize + 7) * step
            a = m.numeric_range(0, end, step)
            b = m.numeric_range(0, end - (1 if step > 0 else -1), step)
            assert a == b and {a: 42}[b] == 42
            assert a != m.numeric_range(0, end + step, step)
            assert a != m.numeric_range(1, end + 1, step)
    else:
        raise KeyError(key)


def formatting(key, regression):
    import humanize as h

    if regression:
        assert h.natural_list(["a", "b"]) == "a and b"
        assert h.fractional(2.5) == "2 1/2"
        assert h.intcomma("4000") == "4,000" and h.intcomma(1200.5) == "1,200.5"
        assert h.intcomma("abc") == "abc"
        assert h.naturalsize(3000) == "3.0 kB"
        assert h.naturaldelta(dt.timedelta(days=2)) == "2 days"
        assert h.precisedelta(dt.timedelta(hours=3)) == "3 hours"
    elif key == "list-input":
        for n, expected in enumerate(["", "0", "0 and 1", "0, 1 and 2"]):
            assert h.natural_list(iter(range(n))) == expected
        assert h.natural_list({"x": 1, "z": 3}.keys()) == "x and z"
    elif key == "year-rounding":
        for days, years in [(900, 2), (930, 3), (1400, 4), (-1435, 4)]:
            assert h.naturaldelta(dt.timedelta(days=days)) == f"{years} years"
    elif key == "whole-fraction":
        for value in (0, 0.9999999, 4.9999999, -2.9999999, -3):
            assert h.fractional(value) == str(round(value))
    elif key == "large-commas":
        for value in [10**401 + 751, -(10**420 + 17), 2**65 + 1]:
            assert h.intcomma(value) == f"{value:,}"
    elif key == "size-carry":
        assert h.naturalsize(-999999) == "-1.0 MB"
        assert h.naturalsize(999999, format="%.3f") == "999.999 kB"
        assert h.naturalsize(999600, format="%.0f") == "1 MB"
        assert h.naturalsize(1024**3 - 1, binary=True) == "1.0 GiB"
        assert h.naturalsize(1024**2 - 1, gnu=True) == "1.0M"
        assert h.naturalsize(10**34) == "10000.0 QB"
    elif key == "distant-time":
        duration = dt.timedelta(days=-800000)
        assert h.naturaltime(duration) == "2,192 years from now"
        assert h.precisedelta(duration) == "2,191 years, 9 months and 10 days"
        now = dt.datetime(2000, 1, 1)
        assert h.naturaltime(dt.datetime(9999, 12, 31), when=now) == "8,005 years from now"
        assert h.naturaltime(dt.timedelta(days=45)).endswith(" ago")
    else:
        raise KeyError(key)


def distribution(key, regression):
    from packaging import tags
    from packaging.metadata import Metadata
    from packaging.requirements import Requirement, InvalidRequirement
    from packaging.specifiers import Specifier, SpecifierSet, InvalidSpecifier

    if regression:
        assert Requirement("a>=1").name == "a"
        assert "2" in SpecifierSet(">=1,<3")
        assert "3" not in SpecifierSet([Specifier("<3")])
        assert next(tags.generic_tags("py3", ["none"], ["linux"])).platform == "linux"
        if key == "lock-name":
            from packaging.pylock import is_valid_pylock_path
            assert is_valid_pylock_path(Path("dir/pylock.toml"))
            assert is_valid_pylock_path(Path("dir/pylock.dev.toml"))
            assert not is_valid_pylock_path(Path("other.toml"))
        if key == "metadata-subclass":
            raises(ExceptionGroup, Metadata.from_raw, {"name": "missing-version"})
    elif key == "lock-name":
        from packaging.pylock import is_valid_pylock_path
        for path in ["pylock.x.toml\n", "dir/pylock.release.toml\n", "pylock.toml\n"]:
            assert not is_valid_pylock_path(Path(path))
    elif key == "empty-platforms":
        tags.platform_tags = lambda: iter(["sentinel"])
        for empty in ([], ()):
            assert not list(tags.cpython_tags((3, 11), ["cp311"], empty))
            assert not list(tags.generic_tags("py3", ["none"], empty))
            assert {t.platform for t in tags.compatible_tags((3, 11), "cp311", empty)} == {"any"}
        assert next(tags.generic_tags("py3", ["none"])).platform == "sentinel"
    elif key == "mixed-specs":
        mixed = SpecifierSet(iter([">=1", Specifier("<3")]))
        assert mixed == SpecifierSet("<3,>=1") and "2" in mixed and "4" not in mixed
        assert all(isinstance(s, Specifier) for s in mixed)
        raises(InvalidSpecifier, SpecifierSet, ["invalid"])
        raises(TypeError, SpecifierSet, [1])
    elif key == "spaced-specs":
        for expr in ["===local,>= 2", "(===local , != 1.2)", "===x, >= 2 ; python_version >= '3'"]:
            parsed = Requirement("demo" + expr)
            assert parsed.specifier == SpecifierSet(expr.split(";")[0].strip(" ()"))
            assert (parsed.marker is None) == (";" not in expr)
        raises(InvalidRequirement, Requirement, "demo===")
    elif key == "metadata-subclass":
        class Custom(Metadata):
            pass

        raw = dict(name="myapp", metadata_version="2.4", version="1", summary="Demo",
                   requires_dist=["other>=2"], description="Details\n")
        expected = Metadata.from_raw(raw).as_rfc822().as_bytes()
        for validate in (True, False):
            for parse, value in [(Custom.from_raw, raw), (Custom.from_email, expected)]:
                result = parse(value, validate=validate)
                assert type(result) is Custom and result.as_rfc822().as_bytes() == expected
        raises(ExceptionGroup, Custom.from_raw, {"name": "missing-version"})
    elif key == "replace-specs":
        class Single(Specifier):
            pass

        class Group(SpecifierSet):
            pass

        for obj in (Single(">=1", prereleases=True), Group(">=1", prereleases=True)):
            assert obj.__replace__() is obj
            reset = obj.__replace__(prereleases=None)
            assert type(reset) is type(obj) and not reset.prereleases and obj.prereleases
        s = Single(">=1", prereleases=True)
        assert str(s.__replace__(operator="<", version="3")) == "<3"
        assert s.__replace__(version="4").prereleases
        raises(InvalidSpecifier, lambda: s.__replace__(operator="??"))
        group = Group(">=1", prereleases=True)
        for value in ["<5", [Specifier("<5")]]:
            updated = group.__replace__(specifiers=value)
            assert str(updated) == "<5" and updated.prereleases and type(updated) is Group
    else:
        raise KeyError(key)


def queries(key, regression):
    import sqlparse
    from sqlparse import sql, tokens

    def first(text):
        return sqlparse.parse(text)[0].tokens[0]

    if regression:
        assert sqlparse.split("select 1; select 2;") == ["select 1;", "select 2;"]
        assert first('a.b AS z').get_real_name() == "b" and first("col").get_real_name() == "col"
        assert isinstance(first("sum(x)"), sql.Function)
        assert not any(isinstance(t, sql.Function) for t in sqlparse.parse("CREATE TABLE t(x INT)")[0])
        assert sqlparse.format("select foo", keyword_case="upper") == "SELECT foo"
    elif key == "partition-keywords":
        for word in ("attach", "detach"):
            assert first(word).ttype == tokens.Keyword
            assert sqlparse.format(word + " part1", keyword_case="upper") == word.upper() + " part1"
    elif key == "where-boundary":
        for word in ("INTERSECT", "InTeRsEcT"):
            tree = sqlparse.parse(f"SELECT a WHERE a>0 {word} SELECT b WHERE b>0")[0]
            assert [str(t).strip() for t in tree if isinstance(t, sql.Where)] == ["WHERE a>0", "WHERE b>0"]
    elif key == "qualified-name":
        assert first("db.owner.table1").get_real_name() == "table1"
        ident = first('x.y.z."Item" AS q')
        assert ident.get_real_name() == "Item" and ident.get_alias() == "q"
    elif key == "create-as":
        for token in ("as", "As"):
            tree = sqlparse.parse(f"create table t {token} select sum(x) {token} total from r")[0]
            assert any(isinstance(t, sql.Identifier) and t.get_alias() == "total"
                       and isinstance(t.tokens[0], sql.Function) for t in tree)
    elif key == "trigger-cases":
        for n in (2, 3):
            body = "UPDATE z SET x=(CASE WHEN y=3 THEN 4 END); " * n
            trigger = "CREATE TRIGGER tr AFTER UPDATE ON z BEGIN " + body + "END;"
            assert sqlparse.split(trigger + " SELECT 5;") == [trigger, "SELECT 5;"]
    elif key == "window-group":
        for window in ("win1", "(partition by a order by b)"):
            ident = first(f"avg(x) over {window} as result")
            assert isinstance(ident, sql.Identifier) and ident.get_alias() == "result"
            fn = ident.tokens[0]
            assert isinstance(fn, sql.Function) and isinstance(fn.tokens[-1], sql.Over)
            assert str(fn.tokens[-1]) == "over " + window
    else:
        raise KeyError(key)


if __name__ == "__main__":
    project, key = sys.argv[1:]
    probe = {"more-itertools": iterators, "humanize": formatting,
             "packaging": distribution, "sqlparse": queries}[project]
    sys.path.insert(0, str(Path.cwd()))
    results = {}
    for kind in ("regression", "behavior"):
        try:
            probe(key, kind == "regression")
            results[kind] = {"passed": True}
        except Exception as error:
            traceback.print_exc()
            results[kind] = {"passed": False, "exception": type(error).__name__}
    print(json.dumps(results))
