## 1. Preparation
- [x] 1.1 Check official public key against the two signed v2.4.0 manifests.
- [x] 1.2 Trace CLI startup, embedded behavior and test launcher network exposure.

## 2. Implementation
- [x] 2.1 Cover default trust selection, overrides, malformed input, embedding and offline startup with hermetic regression checks.
- [x] 2.2 Enable default standalone discovery and isolate test hosts from public polling.
- [x] 2.3 Document public key provisioning, manual installation semantics, opt-out and rotation.

## 3. Verification
- [x] 3.1 Verify explicit staging and activation, rejection paths and affected checks.
- [x] 3.2 Complete independent security review and record verification evidence.
