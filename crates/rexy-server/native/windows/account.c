#include "isolation.h"

#include <sddl.h>
#include <stdio.h>
#include <stdlib.h>

typedef union {
    TOKEN_USER user;
    BYTE buffer[sizeof(TOKEN_USER) + SECURITY_MAX_SID_SIZE];
} User;

static BOOL query_user(HANDLE process, User *data) {
    HANDLE token = NULL;
    if (!OpenProcessToken(process, TOKEN_QUERY, &token)) return FALSE;
    DWORD used = 0;
    DWORD is_container = 0;
    union {
        TOKEN_MANDATORY_LABEL label;
        BYTE buffer[sizeof(TOKEN_MANDATORY_LABEL) + SECURITY_MAX_SID_SIZE];
    } integrity;
    BOOL result = GetTokenInformation(token, TokenUser, data, sizeof(*data), &used) &&
        GetTokenInformation(token, TokenIsAppContainer, &is_container, sizeof(is_container), &used) &&
        !is_container && GetTokenInformation(token, TokenIntegrityLevel, &integrity, sizeof(integrity), &used);
    if (result) {
        PSID level = integrity.label.Label.Sid;
        result = level != NULL && IsValidSid(level) && *GetSidSubAuthorityCount(level) == 1 &&
            *GetSidSubAuthority(level, 0) >= SECURITY_MANDATORY_MEDIUM_RID;
    }
    CloseHandle(token);
    return result;
}

static BOOL verify_peer(const wchar_t *argument, PSID user) {
    wchar_t *end = NULL;
    DWORD pid = wcstoul(argument, &end, 10);
    if (*end != L'\0' || pid == 0 || pid == MAXDWORD) return FALSE;
    HANDLE peer = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (peer == NULL) return FALSE;
    User peer_user;
    BOOL matches = query_user(peer, &peer_user) && EqualSid(user, peer_user.user.User.Sid);
    CloseHandle(peer);
    return matches;
}

int pipe_account(const wchar_t *peer) {
    User data;
    if (!query_user(GetCurrentProcess(), &data)) return 1;
    if (peer != NULL && !verify_peer(peer, data.user.User.Sid)) return 1;
    char *sid = NULL;
    if (!ConvertSidToStringSidA(data.user.User.Sid, &sid)) return 1;
    int printed = puts(sid);
    LocalFree(sid);
    return printed == EOF ? 1 : 0;
}
