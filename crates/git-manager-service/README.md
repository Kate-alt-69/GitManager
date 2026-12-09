# gitmanager.service

The standalone background service owns repository indexing, TaskManager, notifications, preferences, and repository operations. The GPUI application connects through one authenticated local IPC session shared by Main and Mini.

## Startup

The per-user supervisor starts the service in IPC mode:

```text
gitmanager.service --ipc -connect=<pid>-<build-time-SHA>-<path-to-main-binary>
```

- `--ipc` enables the local Named Pipe (Windows) or Unix-domain socket control endpoint.
- `-connect` identifies the UI process that requested the service startup.
- The build SHA is embedded by the `crash-helper` build script and shared by the UI and service builds.
- The service checks the supplied SHA and verifies the PID's executable image path through the operating system before accepting the startup identity.
- When the UI has exited before a later service restart, the supervisor omits the stale `-connect` target but still starts the service in IPC mode.

The service remains independent from the UI lifetime. Closing Main and Mini closes their shared client connection; it does not stop repository indexing or TaskManager.

## IPC session

- One local stream stays open for the lifetime of the UI process.
- Frames use a bounded, length-prefixed payload.
- Every request has a monotonically increasing request ID; the response must echo that ID.
- Client writes and responses are serialized over the shared connection.
- A changed endpoint token causes the client to establish a new session after service restart.
- A command is never automatically replayed after an ambiguous transport failure. The operation may already have completed.
- The endpoint remains protected by a per-user random token and OS-level local socket permissions.

The IPC protocol version is independent of the GPUI view layout. Main and Mini are presentation clients; this service remains the only owner of Git state and background work.
