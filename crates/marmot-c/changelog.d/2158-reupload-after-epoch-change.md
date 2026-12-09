### Fixed

- When a group commit lands while an upload is on the network and is visible as the upload finishes, `marmot_upload_media`, `marmot_upload_media_files` and their client-token forms encrypt the bodies again at the current epoch and upload them again, up to twice, before returning, instead of returning `MARMOT_STATUS_MEDIA_REFERENCE_STALE_EPOCH` (`#2158`). That status remains when the group keeps moving through both re-uploads, or when admission, in the same call or a later token-aware send, applies a commit the upload did not see (`#4140`).
- A file upload that returns an error no longer sets its transfer control's cancellation bit. Dropping an upload in flight, as when the account worker stops, still sets it, and the call then returns `MARMOT_STATUS_TRANSPORT_CLOSED`.
- An upload whose Blossom host does not resolve within 10 seconds fails over to the next server, and fails with the `media host DNS lookup failed` error when none is left, instead of waiting as long as the system resolver. A lookup still running past that bound no longer holds up the upload's error (`#4148`).

### Changed

- Byte uploads (`marmot_upload_media` and `marmot_upload_media_with_client_token`) now block until the upload finishes like file-backed calls, instead of returning `MARMOT_STATUS_ACCOUNT_WORKER_RESPONSE_TIMED_OUT` after 16 minutes; each endpoint attempt keeps its network deadlines, and resolving its host is bounded at 10 seconds (`#2158`, `#4148`). Waiting for one of the account's media admission slots before the upload starts still returns that status after 16 minutes.
