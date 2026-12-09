### Fixed

- When a group commit lands while an upload is on the network and is visible as the upload finishes, `upload_media`, `upload_media_files` and their client-token forms encrypt the file again at the current epoch and upload it again, up to twice, before replying, instead of failing with `MediaReferenceStaleEpoch` (`#2158`). The error remains when the group keeps moving through both re-uploads, or when admission, in the same call or a later token-aware send, applies a commit the upload did not see (`#4140`).
- A file upload that returns an error no longer cancels its `MediaFileTransferControlFfi`. Dropping an upload in flight, as when the account worker stops, still cancels it, and the call then returns `TransportClosed`.
- An upload whose Blossom host does not resolve within 10 seconds fails over to the next server, and fails with the `media host DNS lookup failed` error when none is left, instead of waiting as long as the system resolver. A lookup still running past that bound no longer holds up the upload's error (`#4148`).

### Changed

- Byte uploads (`upload_media` and its client-token form) now wait for the upload like file-backed uploads, instead of failing with `AccountWorkerResponseTimedOut` after 16 minutes; each endpoint attempt keeps its network deadlines, and resolving its host is bounded at 10 seconds (`#2158`, `#4148`). Waiting for one of the account's media admission slots before the upload starts still ends with `AccountWorkerResponseTimedOut` after 16 minutes.
