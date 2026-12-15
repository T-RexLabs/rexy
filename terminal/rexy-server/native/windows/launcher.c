#include "isolation.h"

#include <aclapi.h>
#include <fcntl.h>
#include <io.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

enum { OUTPUT_LIMIT = 32 * 1024, COMMAND_LIMIT = 32767 };

typedef struct {
    HANDLE read;
    HANDLE write;
    size_t size;
    unsigned char bytes[OUTPUT_LIMIT];
} Output;

typedef enum { EXITED, CANCELLED, TIMED_OUT, OUTPUT_LIMITED, IO_FAILED } Termination;

static wchar_t *quote_command(int count, wchar_t *values[], const wchar_t *executable) {
    size_t capacity = 1;
    for (int index = 0; index < count; index++) {
        capacity += 2 * wcslen(index == 0 ? executable : values[index]) + 3;
    }
    if (capacity > COMMAND_LIMIT) return NULL;
    wchar_t *command = malloc(capacity * sizeof(wchar_t));
    if (command == NULL) return NULL;

    wchar_t *next = command;
    for (int index = 0; index < count; index++) {
        const wchar_t *argument = index == 0 ? executable : values[index];
        if (index != 0) *next++ = L' ';
        *next++ = L'"';
        // The Windows C runtime treats backslashes before quotes specially.
        for (;;) {
            size_t slashes = 0;
            while (*argument == L'\\') {
                slashes++;
                argument++;
            }
            if (*argument == L'"' || *argument == L'\0') slashes *= 2;
            while (slashes > 0) {
                *next++ = L'\\';
                slashes--;
            }
            if (*argument == L'\0') break;
            if (*argument == L'"') *next++ = L'\\';
            *next++ = *argument++;
        }
        *next++ = L'"';
    }
    *next = L'\0';
    return command;
}

static BOOL add_environment(wchar_t **next, size_t *space, const wchar_t *key, const wchar_t *value) {
    size_t keys = wcslen(key);
    size_t values = wcslen(value);
    size_t used = keys + values + 2;
    if (used >= *space) return FALSE;
    CopyMemory(*next, key, keys * sizeof(wchar_t));
    (*next)[keys] = L'=';
    CopyMemory(*next + keys + 1, value, (values + 1) * sizeof(wchar_t));
    *next += used;
    *space -= used;
    return TRUE;
}

static BOOL get_environment(wchar_t *block, size_t space,
                            const wchar_t *system, const wchar_t *scratch) {
    wchar_t windows[MAX_PATH];
    UINT length = GetWindowsDirectoryW(windows, MAX_PATH);
    if (length == 0 || length >= MAX_PATH) return FALSE;
    wchar_t *next = block;
    if (!add_environment(&next, &space, L"HOME", scratch) ||
        !add_environment(&next, &space, L"PATH", system) ||
        !add_environment(&next, &space, L"SystemRoot", windows) ||
        !add_environment(&next, &space, L"TEMP", scratch) ||
        !add_environment(&next, &space, L"TMP", scratch) ||
        !add_environment(&next, &space, L"USERPROFILE", scratch) ||
        !add_environment(&next, &space, L"WINDIR", windows)) return FALSE;
    *next = L'\0';
    return TRUE;
}

static void close_handle(HANDLE *handle) {
    if (*handle == NULL || *handle == INVALID_HANDLE_VALUE) return;
    CloseHandle(*handle);
    *handle = NULL;
}

static BOOL create_output(Output *output, SECURITY_ATTRIBUTES *inherit) {
    return CreatePipe(&output->read, &output->write, inherit, 0) &&
        SetHandleInformation(output->read, HANDLE_FLAG_INHERIT, 0);
}

static Termination collect(Output *output, BOOL *more) {
    DWORD available = 0;
    if (!PeekNamedPipe(output->read, NULL, 0, NULL, &available, NULL)) {
        return GetLastError() == ERROR_BROKEN_PIPE ? EXITED : IO_FAILED;
    }
    if (!available) return EXITED;
    unsigned char bytes[4096];
    DWORD count = 0;
    DWORD read = available > sizeof(bytes) ? (DWORD)sizeof(bytes) : available;
    if (!ReadFile(output->read, bytes, read, &count, NULL)) {
        return GetLastError() == ERROR_BROKEN_PIPE ? EXITED : IO_FAILED;
    }
    *more = *more || count > 0;
    size_t space = OUTPUT_LIMIT - output->size;
    size_t length = count > space ? space : count;
    CopyMemory(output->bytes + output->size, bytes, length);
    output->size += length;
    return length < count ? OUTPUT_LIMITED : EXITED;
}

static Termination collect_outputs(Output *out, Output *err, BOOL *more) {
    Termination out_status = collect(out, more);
    Termination err_status = collect(err, more);
    if (out_status == IO_FAILED || err_status == IO_FAILED) return IO_FAILED;
    if (out_status == OUTPUT_LIMITED || err_status == OUTPUT_LIMITED) return OUTPUT_LIMITED;
    return EXITED;
}

static BOOL parent_open(void) {
    HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
    DWORD data = 0;
    return input != NULL && input != INVALID_HANDLE_VALUE &&
        PeekNamedPipe(input, NULL, 0, NULL, &data, NULL) && data == 0;
}

static Termination wait_for_command(HANDLE process, DWORD timeout, Output *out, Output *err) {
    ULONGLONG deadline = GetTickCount64() + timeout;
    for (;;) {
        BOOL more = FALSE;
        Termination status = collect_outputs(out, err, &more);
        if (status != EXITED) return status;
        if (!parent_open()) return CANCELLED;
        if (GetTickCount64() >= deadline) return TIMED_OUT;

        DWORD result = WaitForSingleObject(process, more ? 0 : 10);
        if (result == WAIT_OBJECT_0) return EXITED;
        if (result != WAIT_TIMEOUT) return IO_FAILED;
    }
}

static BOOL send_result(Termination termination, DWORD exit_code, const Output *out, const Output *err) {
    const char *names[] = {"exit", "cancelled", "time_limit", "output_limit"};
    if (termination == IO_FAILED) return FALSE;
    if (_setmode(_fileno(stdout), _O_BINARY) == -1) return FALSE;
    return printf("REXY/1 %s %lu %zu %zu\n", names[termination], (unsigned long)exit_code,
                  out->size, err->size) >= 0 &&
        fwrite(out->bytes, 1, out->size, stdout) == out->size &&
        fwrite(err->bytes, 1, err->size, stdout) == err->size && fflush(stdout) == 0;
}

static int command_error(const char *stage, DWORD error) {
    DWORD code = (error & 0xffff0000UL) == 0x80070000UL ? error & 0xffffUL : error;
    wchar_t message[256];
    DWORD length = FormatMessageW(FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
                                  NULL, code, 0, message, (DWORD)(sizeof(message) / sizeof(*message)), NULL);
    while (length > 0 && (message[length - 1] == L'\r' || message[length - 1] == L'\n' ||
                          message[length - 1] == L' ')) length--;
    char utf8[768];
    int bytes = length == 0 ? 0 : WideCharToMultiByte(CP_UTF8, 0, message, (int)length,
                                                    utf8, (int)sizeof(utf8), NULL, NULL);
    fprintf(stderr, "Windows sandbox %s failed (0x%08lX)", stage, (unsigned long)error);
    if (bytes > 0) fprintf(stderr, ". %.*s", bytes, utf8);
    fputc('\n', stderr);
    return 1;
}

static int run_command(int argc, wchar_t *argv[]) {
    const wchar_t *stage = argv[2];
    const wchar_t *scratch = argv[3];
    const wchar_t *directory = argv[4];
    wchar_t *end = NULL;
    unsigned long timeout = wcstoul(argv[5], &end, 10);
    if (*end != L'\0' || timeout == 0 || timeout > 120000) return command_error("arguments", ERROR_INVALID_PARAMETER);

    wchar_t system[MAX_PATH];
    UINT length = GetSystemDirectoryW(system, MAX_PATH);
    if (length == 0 || length >= MAX_PATH) return command_error("system directory", GetLastError());
    wchar_t system_executable[MAX_PATH * 2];
    const wchar_t *executable = argv[7];
    if (wcscmp(argv[6], L"--system") == 0) {
        if (wcspbrk(executable, L"\\/:") != NULL || wcslen(executable) >= MAX_PATH ||
            swprintf(system_executable, MAX_PATH * 2, L"%ls\\%ls", system, executable) < 0) {
            return command_error("system executable", ERROR_INVALID_PARAMETER);
        }
        executable = system_executable;
    } else if (wcscmp(argv[6], L"--staged") != 0) {
        return command_error("arguments", ERROR_INVALID_PARAMETER);
    }

    wchar_t *command = quote_command(argc - 7, argv + 7, executable);
    wchar_t environment[COMMAND_LIMIT];
    if (command == NULL || !get_environment(environment, COMMAND_LIMIT, system, scratch)) {
        free(command);
        return command_error("command length", ERROR_BUFFER_OVERFLOW);
    }
    Container container = {0};
    PROCESS_INFORMATION process = {0};
    Output output = {0};
    Output errors = {0};
    SECURITY_ATTRIBUTES inherit = {0};
    inherit.nLength = sizeof(inherit);
    inherit.bInheritHandle = TRUE;
    HANDLE input = NULL;
    HANDLE job = NULL;
    int result = 1;

    if (!parent_open()) {
        result = command_error("parent pipe", ERROR_BROKEN_PIPE);
        goto cleanup;
    }
    if (!create_container(&container)) {
        result = command_error("profile", GetLastError());
        goto cleanup;
    }
    if (!grant_access(stage, container.sid, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
                      SUB_CONTAINERS_AND_OBJECTS_INHERIT) || !allow_scratch(scratch, container.sid)) {
        result = command_error("file access policy", GetLastError());
        goto cleanup;
    }
    job = create_job();
    input = CreateFileW(L"NUL", GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE,
                        &inherit, OPEN_EXISTING, 0, NULL);
    if (job == NULL || input == INVALID_HANDLE_VALUE ||
        !create_output(&output, &inherit) || !create_output(&errors, &inherit)) {
        result = command_error("process resources", GetLastError());
        goto cleanup;
    }
    HANDLE handles[] = {input, output.write, errors.write};
    if (!parent_open()) {
        result = command_error("parent pipe", ERROR_BROKEN_PIPE);
        goto cleanup;
    }
    if (!start_isolated(&container, job, executable, command, directory, environment, handles, &process)) {
        result = command_error("isolated process", GetLastError());
        goto cleanup;
    }
    close_handle(&output.write);
    close_handle(&errors.write);
    Termination termination = wait_for_command(process.hProcess, (DWORD)timeout, &output, &errors);
    DWORD exit_code = 0;
    if (termination == EXITED && !GetExitCodeProcess(process.hProcess, &exit_code)) termination = IO_FAILED;
    if (!stop_job(job)) {
        result = command_error("job cleanup", GetLastError());
        goto cleanup;
    }
    close_handle(&job);
    if (termination == EXITED) {
        BOOL more = TRUE;
        while (more && termination == EXITED) {
            more = FALSE;
            termination = collect_outputs(&output, &errors, &more);
        }
    }
    if (!delete_container(&container)) {
        result = command_error("profile cleanup", GetLastError());
        goto cleanup;
    }
    result = send_result(termination, exit_code, &output, &errors) ? 0 : command_error("result", GetLastError());

cleanup:
    if (job != NULL && process.hProcess != NULL) (void)stop_job(job);
    close_handle(&job);
    close_handle(&process.hThread);
    close_handle(&process.hProcess);
    close_handle(&input);
    close_handle(&output.read);
    close_handle(&output.write);
    close_handle(&errors.read);
    close_handle(&errors.write);
    (void)delete_container(&container);
    free(command);
    return result;
}

static BOOL can_read(const wchar_t *path) {
    HANDLE file = CreateFileW(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    if (file == INVALID_HANDLE_VALUE) return FALSE;
    CloseHandle(file);
    return TRUE;
}

static BOOL can_write(const wchar_t *path) {
    HANDLE file = CreateFileW(path, GENERIC_WRITE, 0, NULL, CREATE_NEW, 0, NULL);
    if (file == INVALID_HANDLE_VALUE) return FALSE;
    CloseHandle(file);
    return TRUE;
}

static BOOL scratch_path(wchar_t scratch[COMMAND_LIMIT], const wchar_t *name) {
    DWORD length = GetEnvironmentVariableW(L"TEMP", scratch, COMMAND_LIMIT);
    size_t suffix = wcslen(name) + 1;
    if (length == 0 || length >= COMMAND_LIMIT || suffix > COMMAND_LIMIT - length) return FALSE;
    CopyMemory(scratch + length, name, suffix * sizeof(wchar_t));
    return TRUE;
}

static BOOL write_scratch_marker(const wchar_t *name) {
    wchar_t scratch[COMMAND_LIMIT];
    return scratch_path(scratch, name) && can_write(scratch);
}

static BOOL network_blocked(unsigned short port) {
    WSADATA sockets;
    if (WSAStartup(MAKEWORD(2, 2), &sockets) != 0) return FALSE;
    SOCKET connection = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    BOOL blocked = FALSE;
    if (connection != INVALID_SOCKET) {
        struct sockaddr_in address = {0};
        address.sin_family = AF_INET;
        address.sin_port = htons(port);
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        blocked = connect(connection, (struct sockaddr *)&address, sizeof(address)) != 0;
        closesocket(connection);
    } else {
        blocked = WSAGetLastError() == WSAEACCES;
    }
    WSACleanup();
    return blocked;
}

static int check_fixture(wchar_t *argv[]) {
    if (wcscmp(argv[4], L"two words") || wcscmp(argv[5], L"trailing\\") ||
        wcscmp(argv[6], L"a\"quote") || wcscmp(argv[7], L"")) return 20;
    if (GetEnvironmentVariableW(L"OPENAI_API_KEY", NULL, 0) ||
        GetEnvironmentVariableW(L"SSH_AUTH_SOCK", NULL, 0)) return 21;
    if (!can_read(L"readable") || can_read(L".env") || can_read(argv[2]) ||
        can_write(L"blocked")) return 22;
    if (!write_scratch_marker(L"\\scratch-probe")) return 24;
    if (!network_blocked((unsigned short)wcstoul(argv[3], NULL, 10))) return 25;
    if (_setmode(_fileno(stdout), _O_BINARY) == -1 || _setmode(_fileno(stderr), _O_BINARY) == -1) return 26;
    fputs("fixture stdout\n", stdout);
    fputs("fixture stderr\n", stderr);
    return 0;
}

static int check_tree(void) {
    wchar_t executable[COMMAND_LIMIT];
    wchar_t running[COMMAND_LIMIT];
    DWORD length = GetModuleFileNameW(NULL, executable, COMMAND_LIMIT);
    if (length == 0 || length >= COMMAND_LIMIT || !scratch_path(running, L"\\child-running")) return 30;
    wchar_t wait[] = L"--fixture-wait";
    wchar_t *arguments[] = {executable, wait};
    wchar_t *line = quote_command(2, arguments, executable);
    if (line == NULL) return 31;
    STARTUPINFOW startup = {0};
    startup.cb = sizeof(startup);
    PROCESS_INFORMATION child = {0};
    BOOL started = CreateProcessW(executable, line, NULL, NULL, FALSE, DETACHED_PROCESS,
                                  NULL, NULL, &startup, &child);
    free(line);
    if (!started) return 32;
    close_handle(&child.hThread);
    while (GetFileAttributesW(running) == INVALID_FILE_ATTRIBUTES) {
        if (WaitForSingleObject(child.hProcess, 10) != WAIT_TIMEOUT) {
            close_handle(&child.hProcess);
            return 33;
        }
    }
    close_handle(&child.hProcess);
    if (_setmode(_fileno(stdout), _O_BINARY) == -1) return 34;
    if (fputs("detached child started\n", stdout) == EOF || fflush(stdout) == EOF ||
        !write_scratch_marker(L"\\child-ready")) return 35;
    Sleep(30000);
    return 0;
}

static int check_output_limit(void) {
    unsigned char output[4096];
    memset(output, 'x', sizeof(output));
    for (size_t index = 0; index <= OUTPUT_LIMIT / sizeof(output); index++) {
        if (fwrite(output, 1, sizeof(output), stdout) != sizeof(output)) return 0;
    }
    return fflush(stdout);
}

int wmain(int argc, wchar_t *argv[]) {
    if ((argc == 2 || argc == 3) && wcscmp(argv[1], L"--pipe-account") == 0) {
        return pipe_account(argc == 3 ? argv[2] : NULL);
    }
    if (argc >= 8 && wcscmp(argv[1], L"--run") == 0) return run_command(argc, argv);
    if (argc == 8 && wcscmp(argv[1], L"--fixture") == 0) return check_fixture(argv);
    if (argc == 2 && wcscmp(argv[1], L"--fixture-tree") == 0) return check_tree();
    if (argc == 2 && wcscmp(argv[1], L"--fixture-output") == 0) return check_output_limit();
    if (argc == 3 && wcscmp(argv[1], L"--fixture-echo") == 0) {
        return wprintf(L"%ls", argv[2]) < 0 ? 1 : 0;
    }
    if (argc == 2 && wcscmp(argv[1], L"--fixture-wait") == 0) {
        if (!write_scratch_marker(L"\\child-running")) return 36;
        Sleep(30000);
        return 0;
    }
    return command_error("arguments", ERROR_INVALID_PARAMETER);
}
