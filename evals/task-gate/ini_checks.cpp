// Build a separate executable for the requested API and for existing behavior.
#include "ini.h"
#include "cpp/INIReader.h"
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

using std::string;
using Names = std::vector<string>;

#if INI_CUSTOM_ALLOCATOR
static bool fail_allocation = false;
extern "C" void *ini_malloc(size_t size) {
    return fail_allocation ? nullptr : std::malloc(size);
}
extern "C" void ini_free(void *memory) {
    std::free(memory);
}
#endif

static int collect(void *data, const char *, const char *name, const char *value) {
    auto &events = *static_cast<Names *>(data);
    events.push_back(string(name) + ":" + (value ? value : "(null)"));
    return 1;
}

#define CHECK(expr) do { if (!(expr)) return 42; } while (false)

int main() {
    Names events;
    const string input = "[tools]\nCount=42\n";
    const INIReader reader(input.data(), input.size());
    CHECK(reader.ParseError() == 0);
    CHECK(reader.GetInteger("TOOLS", "count", -1) == 42);
    CHECK(ini_parse_string("abc=v\n  two\n", collect, &events) == 0);
    CHECK(events == Names({"abc:v", "abc:two"}));
    events.clear();

#if defined(PARSE_MESSAGE)
    CHECK(reader.ParseErrorMessage().empty());
    const INIReader absent("no-such-config.ini");
    CHECK(absent.ParseError() == -1 && absent.ParseErrorMessage() == "unable to open file");
    const string bad = "[s]\na=2\n[bad";
    const INIReader failed(bad.data(), bad.size());
    string msg = failed.ParseErrorMessage();
    CHECK(failed.ParseError() == 3 && msg.find("line 3") != string::npos);
    CHECK(msg.find(']') != string::npos && msg.find('=') != string::npos);
    fail_allocation = true;
    const INIReader exhausted(input.data(), input.size());
    CHECK(exhausted.ParseError() == -2 && exhausted.ParseErrorMessage() == "unable to allocate memory");
#elif defined(BARE_CONTINUATION)
    CHECK(ini_parse_string("[ui]\none\n  a\nold=x\ntwo\n  b\n", collect, &events) == 0);
    CHECK(events == Names({"one:(null)", "one:a", "old:x", "two:(null)", "two:b"}));
#elif defined(WIDE_INTEGERS)
    const string data = "min=-9000000000\nmax=0xffffffffffffffff\nx=no\ndec=10000000000";
    const INIReader wide(data.data(), data.size());
    CHECK(wide.GetInteger64("", "min", 5) == -9000000000LL);
    CHECK(wide.GetUnsigned64("", "max", 5) == UINT64_MAX);
    CHECK(wide.GetUnsigned64("", "dec", 5) == 10000000000ULL);
    CHECK(wide.GetInteger64("", "x", -7) == -7);
    CHECK(wide.GetUnsigned64("", "absent", UINT64_MAX) == UINT64_MAX);
#elif defined(CONSISTENT_KEY)
    CHECK(ini_parse_string("verylongkey=x\n  y\nanotherkey\n  z", collect, &events) == 0);
    CHECK(events == Names({"verylon:x", "verylon:y", "another:(null)", "another:z"}));
#elif defined(BUFFER_LENGTH)
    const string data = "k=42more\nb=5";
    CHECK(ini_parse_string_length(data.data(), 0, collect, &events) == 0 && events.empty());
    CHECK(ini_parse_string_length(data.data(), 4, collect, &events) == 0);
    CHECK(events == Names({"k:42"}));
    CHECK(ini_parse_string_length("k=1\n[xx", 7, collect, &events) == 2);
    const INIReader short_input(data.data(), 4);
    CHECK(short_input.Get("", "k", "") == "42" && short_input.Get("", "b", "-") == "-");
#elif defined(SECTION_LIST)
    const string data = "[Beta]\na=9\n[Alpha]\nZ=3\nB=4\n[AlphaX]\nhidden=5\n[alpha]\nz=8";
    const INIReader list(data.data(), data.size());
    CHECK(list.Sections() == Names({"alpha", "alphax", "beta"}));
    CHECK(list.Keys("ALPHA") == Names({"b", "z"}));
    CHECK(list.Keys("missing").empty());
#elif !defined(REGRESSION)
#error Unknown probe
#endif

    puts("passed");
    return 0;
}
