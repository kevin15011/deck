# External path follow-up (#42)

The controlled macOS test uses an isolated trusted project P, a real linked Git worktree W at P/../other and a temporary log L at P/../fixture.log. Each fixture creates its own absolute canonical paths. The scripted ACP adapter sends permission requests through Deck and checks the actual files. The Lead requests reads and delegates. Only the member edits W/readme.

| Runner and role | Policy | Operation and result |
| --- | --- | --- |
| Antigravity Lead | Ask first and YOLO | Native file reads of absolute W/readme and relative L succeed. |
| Antigravity quality | Both | Reads W/readme via relative and absolute paths, reads L and searches one file. Edit is rejected and original contents remain unchanged. |
| Antigravity apply-fast | Both | Same reads, then a relative edit changes W/readme. |
| Claude SDK permission helper | Read-only and writable | Inside and external reads and searches succeed. External edits and creates require write authority. |
| Antigravity after reopen | Trusted | The external read succeeds and the queued prompt is delivered once. |

The read classifier previously rejected valid args when the ACP peer explicitly supplied null rawInput. Single-file grep_search also required a directory inside P even though an eligible external file already worked. The fix treats null as absent for read validation. Malformed non-null inputs, conflicting paths, protected metadata, alias substitution, external recursive searches and unauthorized edits remain restricted. The provider replies for rejected requests are cancellations, not filesystem exceptions.

Independent observation from a delegated investigator found `Path outside the assigned project` for deck_project_inspect and `Operation not permitted` for an external shell listing. Those are distinct restrictions. A native file permission does not expand the project inspector, grant a shell working directory, or override provider and OS isolation. Linux mount behavior and live provider UI were not exercised.

On macOS, cargo test --locked -p deck2 --lib with the Agy, Claude and shared target filters passed 21 tests in 2.78 seconds (252.67 seconds including compilation and lock wait). The strengthened Agy provider and revocation checks passed 14 tests in 3.19 seconds. The final expanded agy_member_external_path_without_consent matrix passed in 4.49 seconds (113.69 seconds total).
