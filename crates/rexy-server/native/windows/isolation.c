#include "isolation.h"

#include <aclapi.h>
#include <bcrypt.h>
#include <sddl.h>
#include <userenv.h>

BOOL create_container(Container *container) {
    unsigned char random[16];
    if (BCryptGenRandom(NULL, random, sizeof(random), BCRYPT_USE_SYSTEM_PREFERRED_RNG) != 0) {
        SetLastError(ERROR_GEN_FAILURE);
        return FALSE;
    }
    const wchar_t digits[] = L"0123456789abcdef";
    CopyMemory(container->name, L"rexy-", 5 * sizeof(wchar_t));
    for (size_t index = 0; index < sizeof(random); index++) {
        container->name[5 + index * 2] = digits[random[index] >> 4];
        container->name[6 + index * 2] = digits[random[index] & 15];
    }
    container->name[37] = L'\0';
    HRESULT result = CreateAppContainerProfile(container->name, L"Rexy command", L"Rexy command",
                                               NULL, 0, &container->sid);
    if (FAILED(result)) {
        container->sid = NULL;
        SetLastError((DWORD)result);
        return FALSE;
    }
    return TRUE;
}

BOOL delete_container(Container *container) {
    if (container->sid == NULL) return TRUE;
    FreeSid(container->sid);
    container->sid = NULL;
    HRESULT result = DeleteAppContainerProfile(container->name);
    if (FAILED(result)) {
        SetLastError((DWORD)result);
        return FALSE;
    }
    return TRUE;
}

BOOL grant_access(const wchar_t *path, PSID sid, DWORD mask, DWORD inheritance) {
    PACL old_acl = NULL;
    PSECURITY_DESCRIPTOR original = NULL;
    DWORD result = GetNamedSecurityInfoW(path, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION,
                                         NULL, NULL, &old_acl, NULL, &original);
    if (result != ERROR_SUCCESS) {
        SetLastError(result);
        return FALSE;
    }

    EXPLICIT_ACCESSW entry = {0};
    entry.grfAccessPermissions = mask;
    entry.grfAccessMode = SET_ACCESS;
    entry.grfInheritance = inheritance;
    BuildTrusteeWithSidW(&entry.Trustee, sid);
    PACL new_acl = NULL;
    result = SetEntriesInAclW(1, &entry, old_acl, &new_acl);
    if (result == ERROR_SUCCESS) {
        result = SetNamedSecurityInfoW((wchar_t *)path, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION,
                                      NULL, NULL, new_acl, NULL);
    }
    LocalFree(new_acl);
    LocalFree(original);
    SetLastError(result);
    return result == ERROR_SUCCESS;
}

BOOL allow_scratch(const wchar_t *path, PSID sid) {
    PSECURITY_DESCRIPTOR descriptor = NULL;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
            L"S:(ML;OICI;NW;;;LW)", SDDL_REVISION_1, &descriptor, NULL)) return FALSE;
    PACL label = NULL;
    BOOL present = FALSE;
    BOOL defaulted = FALSE;
    if (!GetSecurityDescriptorSacl(descriptor, &present, &label, &defaulted) || !present) {
        LocalFree(descriptor);
        SetLastError(ERROR_INVALID_SECURITY_DESCR);
        return FALSE;
    }
    DWORD result = SetNamedSecurityInfoW((wchar_t *)path, SE_FILE_OBJECT, LABEL_SECURITY_INFORMATION,
                                         NULL, NULL, NULL, label);
    LocalFree(descriptor);
    if (result != ERROR_SUCCESS) {
        SetLastError(result);
        return FALSE;
    }
    return grant_access(path, sid, FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE |
                        DELETE | FILE_DELETE_CHILD, SUB_CONTAINERS_AND_OBJECTS_INHERIT);
}

HANDLE create_job(void) {
    HANDLE job = CreateJobObjectW(NULL, NULL);
    if (job == NULL) return NULL;
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits = {0};
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE |
        JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_JOB_MEMORY |
        JOB_OBJECT_LIMIT_JOB_TIME;
    limits.BasicLimitInformation.ActiveProcessLimit = 32;
    limits.BasicLimitInformation.PerJobUserTimeLimit.QuadPart = 90LL * 10000000LL;
    limits.JobMemoryLimit = (SIZE_T)1024 * 1024 * 1024;
    if (SetInformationJobObject(job, JobObjectExtendedLimitInformation, &limits, sizeof(limits))) {
        return job;
    }
    DWORD error = GetLastError();
    CloseHandle(job);
    SetLastError(error);
    return NULL;
}

BOOL stop_job(HANDLE job) {
    if (!TerminateJobObject(job, ERROR_CANCELLED)) return FALSE;
    ULONGLONG deadline = GetTickCount64() + 2000;
    for (;;) {
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION accounting = {0};
        if (!QueryInformationJobObject(job, JobObjectBasicAccountingInformation,
                                       &accounting, sizeof(accounting), NULL)) return FALSE;
        if (accounting.ActiveProcesses == 0) return TRUE;
        if (GetTickCount64() >= deadline) {
            SetLastError(ERROR_TIMEOUT);
            return FALSE;
        }
        Sleep(10);
    }
}

static BOOL verify_token(HANDLE process, PSID sid) {
    HANDLE token = NULL;
    if (!OpenProcessToken(process, TOKEN_QUERY, &token)) return FALSE;

    DWORD bytes = 0;
    DWORD app_container = 0;
    if (!GetTokenInformation(token, TokenIsAppContainer, &app_container, sizeof(app_container), &bytes)
        || !app_container) {
        CloseHandle(token);
        return FALSE;
    }
    BYTE storage[sizeof(TOKEN_APPCONTAINER_INFORMATION) + SECURITY_MAX_SID_SIZE];
    ZeroMemory(storage, sizeof(storage));
    BOOL matches = GetTokenInformation(token, TokenAppContainerSid, storage, sizeof(storage), &bytes);
    if (matches) {
        TOKEN_APPCONTAINER_INFORMATION info;
        CopyMemory(&info, storage, sizeof(info));
        matches = info.TokenAppContainer != NULL && EqualSid(info.TokenAppContainer, sid);
    }
    if (matches) {
        union {
            TOKEN_GROUPS groups;
            BYTE buffer[256];
        } capabilities;
        matches = GetTokenInformation(token, TokenCapabilities, &capabilities,
                                      sizeof(capabilities), &bytes)
            && capabilities.groups.GroupCount == 0;
    }
    if (matches) {
        union {
            TOKEN_MANDATORY_LABEL label;
            BYTE buffer[sizeof(TOKEN_MANDATORY_LABEL) + SECURITY_MAX_SID_SIZE];
        } integrity;
        matches = GetTokenInformation(token, TokenIntegrityLevel, &integrity,
                                      sizeof(integrity), &bytes);
        if (matches) {
            PSID level = integrity.label.Label.Sid;
            matches = level != NULL && IsValidSid(level) && *GetSidSubAuthorityCount(level) == 1 &&
                *GetSidSubAuthority(level, 0) <= SECURITY_MANDATORY_LOW_RID;
        }
    }
    CloseHandle(token);
    return matches;
}

static BOOL create_suspended(const Container *container, HANDLE job,
                             const wchar_t *executable, wchar_t *command, const wchar_t *directory,
                             wchar_t *environment, HANDLE handles[3], PROCESS_INFORMATION *process) {
    const DWORD count = 4;
    SIZE_T bytes = 0;
    if (InitializeProcThreadAttributeList(NULL, count, 0, &bytes) ||
        GetLastError() != ERROR_INSUFFICIENT_BUFFER) return FALSE;
    LPPROC_THREAD_ATTRIBUTE_LIST attributes = HeapAlloc(GetProcessHeap(), 0, bytes);
    if (attributes == NULL) {
        SetLastError(ERROR_OUTOFMEMORY);
        return FALSE;
    }
    BOOL initialized = InitializeProcThreadAttributeList(attributes, count, 0, &bytes);
    SECURITY_CAPABILITIES security = {0};
    security.AppContainerSid = container->sid;
    DWORD opt_out = PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT;
    BOOL ready = initialized &&
        UpdateProcThreadAttribute(attributes, 0, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                                  &security, sizeof(security), NULL, NULL) &&
        UpdateProcThreadAttribute(attributes, 0, PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
                                  &opt_out, sizeof(opt_out), NULL, NULL) &&
        UpdateProcThreadAttribute(attributes, 0, PROC_THREAD_ATTRIBUTE_JOB_LIST,
                                  &job, sizeof(job), NULL, NULL) &&
        UpdateProcThreadAttribute(attributes, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                                  handles, sizeof(HANDLE) * 3, NULL, NULL);

    STARTUPINFOEXW startup = {0};
    startup.StartupInfo.cb = sizeof(startup);
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[2];
    startup.lpAttributeList = attributes;
    DWORD flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_NO_WINDOW |
        CREATE_UNICODE_ENVIRONMENT;
    BOOL started = ready && CreateProcessW(executable, command, NULL, NULL, TRUE, flags,
                                           environment, directory, &startup.StartupInfo, process);
    DWORD error = GetLastError();
    if (initialized) DeleteProcThreadAttributeList(attributes);
    HeapFree(GetProcessHeap(), 0, attributes);
    SetLastError(error);
    return started;
}

BOOL start_isolated(const Container *container, HANDLE job,
                    const wchar_t *executable, wchar_t *command, const wchar_t *directory,
                    wchar_t *environment, HANDLE handles[3], PROCESS_INFORMATION *process) {
    if (!create_suspended(container, job, executable, command, directory,
                          environment, handles, process)) return FALSE;
    BOOL member = FALSE;
    if (!IsProcessInJob(process->hProcess, job, &member) || !member ||
        !verify_token(process->hProcess, container->sid)) {
        TerminateProcess(process->hProcess, ERROR_ACCESS_DENIED);
        SetLastError(ERROR_ACCESS_DENIED);
        return FALSE;
    }
    return ResumeThread(process->hThread) != (DWORD)-1;
}
