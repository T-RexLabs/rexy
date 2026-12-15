#ifndef REXY_ISOLATION_H
#define REXY_ISOLATION_H

#define WIN32_LEAN_AND_MEAN
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#include <winsock2.h>
#include <windows.h>

typedef struct {
    wchar_t name[40];
    PSID sid;
} Container;

BOOL create_container(Container *container);
BOOL delete_container(Container *container);
BOOL grant_access(const wchar_t *path, PSID sid, DWORD mask, DWORD inheritance);
BOOL allow_scratch(const wchar_t *path, PSID sid);
HANDLE create_job(void);
BOOL stop_job(HANDLE job);
int pipe_account(const wchar_t *peer);
BOOL start_isolated(const Container *container, HANDLE job,
                    const wchar_t *executable, wchar_t *command, const wchar_t *directory,
                    wchar_t *environment, HANDLE handles[3], PROCESS_INFORMATION *process);

#endif
