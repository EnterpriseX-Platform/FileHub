# API notes

## Folder encryption fields

`GET /api/folders` and `POST /api/folders` return two fields:

- `encrypted`: this folder's own setting only (chosen when it was created).
- `effective_encrypted`: whether new files in this folder are encrypted, after
  inheriting from parent folders and the basket. This is what the Folder
  details screen shows. Use this one to know how a file will be stored.

## Rate limits

Uploads are limited per person per minute (`UPLOAD_RATE_PER_MIN`, default 60).
Limits count in one-minute windows. Past the limit the API answers:

    HTTP 429
    Retry-After: <seconds until the next window>
    {"code":"rate_limited","error":"…","retry_after":<seconds>}

Wait `Retry-After` seconds, then send the same request again.

## Where a file came from

Every upload records its origin once; nobody can edit it afterwards.
`GET /api/files/:id/origin` returns it (the file's Details panel shows it, and
Search matches on these values).

| Field | Form field (`/api/files`, `/api/files/batch`, `/FileService/upload`) | Header (any upload) |
|---|---|---|
| Source system code | `systemCode` / `sourceSystem` | `X-FileHub-Source` |
| Person who sent it in the source system | `userId` / `username` / `uploadedBy` / `sourceUser` | `X-FileHub-User` |
| Organisation code | `orgCode` / `departmentCode` / `agencyCode` | `X-FileHub-Org` |
| Reference number (request / document no.) | `refNo` / `referenceNo` / `documentNo` / `requestNo` | `X-FileHub-Ref` |
| Source screen | `screenCode` / `sourceScreen` / `pageCode` (else the uploading page) | `X-FileHub-Screen` |

`channel` is `web`, `api` (API key) or `connector`, with the connector's name.
For `web` (a signed-in person) the person is their own account; a typed
`userId` is ignored.

A file filed under "Unassigned organisation" because its organisation code
wasn't registered yet moves to that organisation's folder automatically (within
10 minutes) once the organisation is added.

## Removing a file from a source system

FileHub keeps a file until someone deletes it; it can't tell when a source
system stops using one. When a person removes an attachment in the source
system (before or after saving), the source system calls
`POST /FileService/moveFileToTrash {"fileId": "...", "type": "FILE"}` (or the
older `POST /FileService/deleteFile {"fileId": "..."}`). The file goes to Trash
and can be restored until Trash is emptied.

## Statuses per basket

Basket Settings → Statuses has a "Use statuses" switch. Off: status is hidden,
can't be changed (`POST /api/files/:id/status` answers 400), doesn't lock
content, and files don't appear in "Awaiting my review".

## Connector call log

Every call on `/FileService/...` is logged — reads too (list, download,
details) — with the connector, method, path, result, page and time taken.
Admin → Connectors → Calls shows it; `GET /api/admin/connector-calls?connector=&limit=&offset=`
returns it. Kept 180 days. File actions (upload, rename, trash, status) also
appear in Admin → Activity log as before.

## Permissions notes

- Admin pages and Reports are for administrators; other roles get 403 from
  `/api/reports/*` and a refusal page in the browser.
- A file whose status locks content can't be sent to Trash or moved (to
  another folder or basket, alone or inside a folder) by someone below Manage
  (409 `content_locked`). A folder holding such files can't be deleted or moved
  below Manage either. The web menus hide Move and Delete in those cases.
- `POST /api/acl/levels {"ids": [...]}` returns the caller's level per file
  (0 none, 1 view, 2 edit, 3 manage); file menus are built from it.
