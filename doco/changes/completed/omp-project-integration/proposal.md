<!-- doco:change mode=proposal-only -->
<!-- doco:lifecycle v=1 created-at=2027-01-02T04:40:07Z completed-at=2027-01-02T04:45:42Z archived-at=- -->
# omp-project-integration

## Purpose
Include the local OMP ACP adapter in the normal Agent registry and setup. Registration and CLI installation remain separate.

## Scope and acceptance
Discover the installed OMP CLI through the normal executable lookup. Preserve the shared Agent enable and disable settings and the optional absolute launcher override. Exercise OMP in the existing Desktop Agent test suite using the configured DeepSeek route. Record the observed admission coverage. Preserve the local control boundary.

## Result
The application includes OMP in the standard setup and Agent registry. Windows detects the standard OMP installation directory. The existing launcher override is optional. LAN visitors remain limited to read-only observation of shared OMP sessions.

## Verification

Windows Desktop live Agent acceptance passed the chat-omp case on OMP 19.9.2 using the configured DeepSeek v4 Flash route. Both turns confirmed the same route with native high effort. The case reopened the saved conversation, retained both replies, and verified cleanup. All five frames passed visual review. The artifact is desktop-qa-okd7va in the system temporary directory. Seven runner planning tests and the shared registration regression passed. This run covers the chat workflow. The full P0 matrix has not been certified.
