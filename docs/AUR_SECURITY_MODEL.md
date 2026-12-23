# Auralis Universal Runtime — Security Model

## 1. Security Philosophy

**Strict-by-default**: No application executes with unrestricted system access. All runtimes operate under explicit permission grants. The kernel remains independent and minimal; AUR does not expand kernel interfaces for compatibility runtimes.

**Untrusted input**: All packages, executables, and disk images are treated as untrusted input until proven otherwise through deterministic detection and explicit permission grants.

**Crash isolation**: Application crashes must not terminate the host OS or other running applications.

**Capability model**: Permissions are granted at runtime selection, not application launch time.

## 2. Sandbox Architecture

```
+----------------------+     +--------------------------+
|  Application Process |     |  AUR Sandbox Enforcer    |
+----------+-----------+     +-----------+--------------+
           |                            |
           | (syscalls)                 | (permissions)
           v                            v
+----------+-----------+  +--------------------------+
|   Kernel Interface   |  |  Permission Database   |
+----------+-----------+  +--------------------------+
           |
           | (grants/rejects)
           v
+----------+-----------+
|  Compatibility Runtime|
+----------------------+
```

### 2.1 Sandbox Enforcer

The sandbox enforcer sits between the compatibility runtime and the kernel, mediating all syscall requests:

**Intercepted syscalls**:
- `open(path, flags, mode)` — filesystem access check
- `read(fd, buf, count)` — filesystem read check
- `write(fd, buf, count)` — filesystem write check
- `close(fd)` — filesystem close (audit only)
- `mmap(addr, len, prot, flags, fd, offset)` — memory mapping check
- `exit(status)` — process termination audit
- `brk(addr)` — heap boundary check
- `mprotect(addr, len, prot)` — memory protection change check

**Enforcement logic**:
```
syscall request
    |
    v
  check_permission(syscall, application_id)
    |
    +-- granted -> forward to kernel
    +-- denied -> return error code (EPERM, EACCES)
    +-- blocked -> terminate process with status
```

### 2.2 Permission Database

Each registered application has a permission profile:

```
application_permission_profile:
    filesystem: {paths: ["/home/user/docs"], mode: "read+write"}
    network: {enabled: false, destinations: []}
    process: {max_children: 0, no_fork: true}
    memory: {heap_limit: 67108864, stack_limit: 8388608}
    devices: {list: [], access: "none"}
```

**Permission operations**:
- `grant(application_id, category, details)` — add or expand permissions
- `revoke(application_id, category)` — remove permissions
- `check(application_id, category, operation)` — verify current permissions

### 2.3 Filesystem Isolation

**Per-application root**:
Each application sees a virtualized filesystem root. Permitted paths are relative to this root.

**Default isolation**:
- Applications cannot access paths outside their permitted set
- Home directory: `~/` accessible only if explicitly permitted
- System directories: `/bin`, `/lib`, `/usr/` inaccessible by default
- Temporary files: `/tmp/` accessible if permitted

**Path resolution**:
```
requested_path
    |
    v
  normalize(resolve symlinks, ..)
    |
    v
  check_against_profile(application_id, path)
    |
    +-- permitted -> allow
    +-- not permitted -> deny with EACCES
```

### 2.4 Network Permissions

**Default**: Network access disabled for all applications.

**Granting network access**:
```
network_permission:
    enabled: true
    allow_destinations: ["example.com", "192.168.1.0/24"]
    deny_destinations: ["10.0.0.0/8"]
    protocol: "tcp+udp"
    ports: [80, 443, 8080]
```

**Denying network access**:
- All outbound connections rejected
- Inbound connections not applicable (application-initiated only)

### 2.5 Memory and CPU Limits

**Memory limits**:
- **Heap limit**: Maximum program break address (`brk` syscall exceeds limit → `ENOMEM`)
- **Stack limit**: Maximum stack size (`mprotect` guard pages enforce this)
- **Total memory**: Physical memory consumption tracked per application

**CPU limits** (future):
- **Time slicing**: Maximum runtime per time quantum
- **Priority**: Normal vs. real-time scheduling
- **Core affinity**: Which CPU cores the application may use

### 2.5 Crash Isolation

**SIGSEGV handling**: Faulty memory access terminates only the application process, not the host.

**Signal delivery**: Signals delivered only to the target application; signal handlers installed by the host are not affected.

**Exit status**: Application exit status reported to caller; host continues execution.

## 3. Permission Workflow

```
+----------------------+        +----------------------+
|  User/Launcher       |        |  AUR Sandbox         |
+----------+-----------+        +----------+-----------+
                 |                      |
    request_execution      | (mediated syscalls)
                 |                      v
                 |              +-------------+
                 +------------->| check_perm  |
                               +-------------+
                                      |
                               +-----v-----+
                               | grant/revoke|
                               +-----+-----+
                                      |
                                      v
                               +-----v-----+
                               | enforce     |
                               +-----+-----+
                                      |
                                      v
                               +-----v-----+
                               | report      |
                               +-----+-----+
                                      |
                                      v
                               +-----v-----+
                               | terminate   |
                               +-----+-----+
```

### 3.1 Application Launch Flow

```
1. User selects application for execution
2. AUR detects format (if not already known)
3. Runtime registry shows available runtimes for format
4. User selects runtime (or auto-selection)
5. Permission dialog presented:
   - "Allow filesystem access to ~/documents?"
   - "Allow network connectivity?"
   - "Allow process creation?"
6. User grants/rejects permissions
7. Permission profile created/updated
8. Sandbox enforcer activated with granted permissions
9. Compatibility runtime started with sandbox constraints
10. Execution begins; sandbox monitors all syscalls
11. On crash or exit: status reported, permissions released
```

### 3.2 Runtime Permission Revocation

```
revoke(application_id, category):
    remove from permission_profile[application_id][category]
    update_sandbox_enforcer(application_id)
    notify_user(permission_revoked, category)
    if critical_permission_revoked:
        terminate_application(application_id)
```

## 4. Security Requirements (from Spec)

### 4.1 Requirements Verification

| Requirement | Status | Implementation |
|------------|--------|----------------|
| Strict-by-default sandboxing | ✅ Planned | Sandbox enforcer design complete; not yet implemented |
| Per-application filesystem permissions | ✅ Planned | Permission database design; path isolation not yet coded |
| Network permissions | ✅ Planned | Permission categories defined; enforcement not yet coded |
| Process isolation | ✅ Planned | Sandbox architecture designed; kernel syscall mediation not yet implemented |
| Memory and CPU limits | ✅ Planned | Limit values defined; enforcement not yet coded |
| Application termination | ✅ Planned | Architecture includes terminate flow; not yet coded |
| Crash isolation | ✅ Planned | Architecture includes crash isolation; not yet kernel-implemented |
| Runtime permission revocation | ✅ Planned | API defined; not yet implemented |
| Treat downloaded packages as untrusted | ✅ Planned | Detection + sandbox philosophy; not yet coded for real packages |

### 4.2 Security Principles

- **Never trust file extensions**: Always use magic byte detection
- **Default-deny all permissions**: User must explicitly grant access
- **Least privilege**: Grant only what is necessary for the application to function
- **Fail-safe defaults**: Deny by default; explicit grant required for access
- **Complete mediation**: All syscalls checked against permission profile
- **Separation of privileges**: Sandbox enforcer separate from compatibility runtimes
- **Auditability**: All permission checks and violations logged

## 5. Threat Model

### 5.1 Threats

| Threat | Vector | Mitigation |
|--------|--------|------------|
| Malicious executable | User executes untrusted binary | Detection + sandbox + permission check |
| Privilege escalation | Application exploits syscall | Sandbox enforced syscall filtering |
| Information leakage | Application reads secret files | Filesystem permission isolation |
| Denial of service | Application consumes all memory | Memory limits + crash isolation |
| Network compromise | Application makes malicious connections | Network permission filtering |
| Cross-application attack | One application reads another's data | Per-application filesystem isolation |

### 5.2 Risk Levels

| Risk | Likelihood | Impact | Overall |
|------|------------|--------|---------|
| Untrusted binary execution | High | Medium | Medium |
| Filesystem data leakage | Medium | High | High |
| Network-based attack | Low | High | Medium |
| Memory exhaustion | Medium | Medium | Medium |
| Crash stability impact | High | Low | Low |

## 6. Compliance

### 6.1 Security Standards Alignment

| Standard | Alignment | Notes |
|----------|-----------|-------|
| Principle of least privilege | ✅ Full | Permissions granted only what's needed |
| Defense in depth | ✅ Planned | Multiple layers: detection + sandbox + permissions |
| Secure by design | ✅ Full | Security considered from architectural start |
| Fail-safe defaults | ✅ Full | Deny by default; explicit grants required |
| Common Criteria EAL2+ | ⚠️ Not applicable | AUR is research/educational OS |

### 6.2 Security Testing

**Tests to implement**:
- `SF-001`: Unknown format rejected (no execution attempted)
- `SF-002`: Format detected, no permissions granted → execution denied
- `SF-003`: Partial permissions → limited functionality
- `SF-004`: Full permissions → application executes within bounds
- `SF-005`: Permission revocation during execution → graceful termination
- `SF-006`: Malformed file does not trigger kernel panic
- `SF-007`: Cross-application data separation verified

**Tests to avoid**:
- Claiming sandbox is "unbreakable"
- Claiming any format is "safe to execute" without runtime readiness
- Executing untrusted applications without detection + permission flow

---

*Security model version: 0.1*
*Last updated: 2026-12-23*
*Implementation status: Architecture documented; code implementation pending.*