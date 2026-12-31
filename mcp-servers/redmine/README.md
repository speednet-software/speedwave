# MCP Redmine Worker

Isolated Redmine MCP server with per-service token isolation for Speedwave.

## Overview

**Version**: 0.55.0  
**Port**: 3003 (internal Docker network)  
**Protocol**: MCP 2025-03-26 (Streamable HTTP)

This worker provides **32 Redmine tools** via the Model Context Protocol:

- 6 issue operations (list, show, search, create, update, comment)
- 3 attachment operations (add, download, delete)
- 3 time entry operations (list, create, update)
- 3 journal operations (list, update, delete)
- 3 user operations (list, resolve, current user)
- 4 project operations (list, show, search, versions)
- 5 category operations (list, show, create, update, delete)
- 3 relation operations (list, create, delete)
- 2 configuration operations (mappings, config)

## Architecture

### Security Model

**Blast Radius Containment**:

- ONLY has access to Redmine API key (mounted RO from `/tokens/api_key`)
- No access to other service tokens (Slack, SharePoint, etc.)
- Mounts the project directory `/workspace:rw`: the attachment tools read files from it and `downloadAttachment` writes under `/workspace/.speedwave/redmine/`
- If compromised, only Redmine data is exposed

**Token Isolation**:

```
Host:           ~/.speedwave/tokens/PROJECT/api_key [600]
Container:      /tokens/api_key [RO mount]
Process:        Read-only, cannot modify tokens
```

The worker reads `api_key` and `config.json` on every tool call, so a changed, added or removed file applies to the next call without a restart.

**Configuration**:

```
Host:           ~/.speedwave/config/PROJECT/project.json
Container:      /project/project.json [RO mount]
Contains:       Redmine URL, mappings (status, priority, tracker, activity)
```

### Network Isolation

- Internal Docker network only (no external ports)
- Accessed via `http://mcp-redmine:3003` from Claude container
- Origin validation (CVE-SPEED-001 fix)
- Rate limiting: 100 requests/minute per session

## Tools Reference

Every tool rejects, before anything is sent to Redmine:

- a parameter its `inputSchema` does not declare (the error names it and lists the accepted ones);
- a missing, `null`, or empty required parameter;
- a numeric ID parameter (`*_id` declared as a number) that is not a positive integer or its digit string (the error names the parameter, never the value);
- a name together with its `_id` twin, e.g. `status` and `status_id`;
- arguments passed as anything other than an object of named parameters.

### Issue Operations

#### 1. listIssueIds

List issue IDs with optional filters.

**Parameters**:

- `project_id` (string, optional): Filter by project ID/identifier. The configured project can be given as its number or its identifier.
- `status` (string, optional): `open` (default), `closed`, `*`, or a status name from the mappings
- `status_id` (number or string, optional): Status ID, or `open` / `closed` / `*`
- `assigned_to` (string, optional): `me`, a user ID, or a username
- `assigned_to_id` (number, optional): Assignee user ID
- `tracker_id` (number, optional): Filter by tracker
- `priority_id` (number, optional): Filter by priority
- `fixed_version_id` (number, optional): Filter by target version (from `listVersions`)
- `category_id` (number or string, optional): Filter by category (from `listCategories`), passed to Redmine unchanged: `5`, `"5|6"` (any of), `"!5"` (not), `"!*"` (no category), `"*"` (any), history operators `ev`, `!ev`, `cf`. Redmine skips this filter on a query without a project, so the call fails before any request unless `project_id` or the integration Project ID is set
- `parent_id` (number, optional): Filter by parent issue
- `start_date`, `due_date`, `done_ratio`, `is_private`, `watcher_id` (string, optional): Redmine filter expression passed unchanged, e.g. `"<=2026-11-30"`, `"<=99"`, `"><2026-11-01|2026-11-30"`, `"me"`
- `cf` (object, optional): Custom field filters, a map of custom field ID to a Redmine filter expression, sent as `cf_<id>`, e.g. `{ "1": "2.4" }`; keys must be digits and values strings, otherwise the call is rejected
- `limit` (number, optional): Max results (1-100, default 25)
- `offset` (number, optional): Pagination offset (default 0)

Without `status`, Redmine returns open issues only; pass `status: "*"` to include
closed ones, e.g. when counting every issue in a target version or every subtask.

**Example**:

```json
{
  "status": "open",
  "assigned_to": "me",
  "fixed_version_id": 87,
  "limit": 50
}
```

#### 2. getIssueFull

Get detailed information about a specific issue. Returns the issue object itself
(not wrapped in `issue`); `fixed_version`, `assigned_to`, `category`, and `parent`
are absent while unset.

**Parameters**:

- `issue_id` (number, required): Issue ID
- `include` (array, optional): `journals` (comments with `private_notes`, `details`, `created_on`, `updated_on`), `attachments`, `relations`, `children`, `watchers` (users set with `watcher_user_ids`), `changesets`, `allowed_statuses`

Custom fields come back as `{ id, name, value, multiple }`.

#### 3. searchIssueIds

Search issues by text query. Returns matching IDs only.

**Parameters**:

- `query` (string, required): Search query
- `project_id` (string, optional): Limit to specific project. The configured project can be given as its number or its identifier.
- `limit` (number, optional): Max results (default 25)

#### 4. createIssue

Create a new issue.

**Parameters**:

- `project_id` (string, required): Project ID/identifier. The configured project can be given as its number or its identifier.
- `subject` (string, required): Issue title
- `description` (string, optional): Textile markup description
- `tracker_id` (number, optional): Tracker ID (Bug, Feature, etc.)
- `status_id` (number, optional): Status ID
- `priority_id` (number, optional): Priority ID
- `assigned_to_id` (number, optional): Assigned user ID
- `parent_issue_id` (number, optional): Parent issue (for subtasks)
- `estimated_hours` (number, optional): Estimated hours
- `fixed_version_id` (number, optional): Target version (from `listVersions`)
- `category_id` (number, optional): Category (from `listCategories`) of the issue's project; a category with a default assignee sets the assignee when none is given
- `start_date`, `due_date` (string, optional): `YYYY-MM-DD`
- `done_ratio` (number, optional): Percent done, 0 to 100
- `is_private` (boolean, optional): Private issue
- `custom_fields` (array, optional): `[{ id, value }]`; `value` is an array for a multiple field
- `watcher_user_ids` (number[], optional): Users to add as watchers (Redmine accepts them only on create)
- `file_paths` (string[], optional): 1 to 10 paths under `/workspace` to attach to the new issue

Returns the whole issue as Redmine holds it after the write, plus `ignored_fields`: the sent fields the issue does not hold (no permission, a field disabled for the tracker, or a value derived from status or subtasks; for a custom field, one not enabled for the project or tracker or not editable by the user), with a `message` when it is not empty. Custom fields are listed as `custom_fields.<id>`; `notes`, `private_notes` and `project_id` are not verified.

Empty values follow one rule on every write field: omitted means unchanged, `null` clears a clearable field (its schema type includes `null`; a text field is sent as `""`), `null` on another field is an error, and `''` is an error. Values are type-checked before sending: dates are real `YYYY-MM-DD` dates, `done_ratio` is a whole number from 0 to 100, `estimated_hours` is not negative, `is_private` and `private_notes` are booleans. An error names the field and nothing reaches Redmine.

#### 5. updateIssue

Update an existing issue. Returns the whole issue as Redmine holds it after the update
plus `ignored_fields` (see `createIssue`), so every changed field can be checked. A call
with no field fails instead of sending an empty update. Empty values follow the rule of
`createIssue`.

**Parameters**:

- `issue_id` (number, required): Issue ID to update
- `project_id` (string, optional): Move the issue to another project. The configured project can be given as its number or its identifier.
- `subject` (string, optional): New subject
- `description` (string or null, optional): New description (Textile markup); `null` clears it
- `tracker_id` / `tracker` (number / string, optional): New tracker, by ID or mapped name
- `status_id` / `status` (number / string, optional): New status, by ID or mapped name
- `priority_id` / `priority` (number / string, optional): New priority, by ID or mapped name
- `assigned_to_id` (number or null, optional): New assigned user ID; `null` unassigns
- `assigned_to` (string, optional): Assignee name, or `'me'` to assign to the current authenticated user (resolved via `resolveUser`)
- `parent_issue_id` (number or null, optional): New parent issue (must be in the configured project when scoped); `null` detaches it
- `estimated_hours` (number or null, optional): New estimated hours; `null` clears them
- `fixed_version_id` (number or null, optional): New target version, an open one from `listVersions`; `null` clears it
- `category_id` (number or null, optional): New category from `listCategories`; `null` clears it
- `start_date`, `due_date` (string or null, optional): `YYYY-MM-DD`; `null` clears it
- `done_ratio` (number, optional): Percent done, 0 to 100
- `is_private` (boolean, optional): Private issue
- `custom_fields` (array, optional): `[{ id, value }]`; `value: null` clears that field
- `notes` (string, optional): Update notes/comment (Textile markup)
- `private_notes` (boolean, optional): Make the notes of this update private

#### 6. commentIssue

Add a comment to an issue.

**Parameters**:

- `issue_id` (number, required): Issue ID
- `notes` (string, required): Comment text (Textile markup)

### Attachment Operations

Files move between `/workspace` and Redmine as streams, so the worker's memory does not grow with the file; the only size limit is the Redmine server's. List attachment IDs with `getIssueFull` and `include: ["attachments"]`.

#### addAttachment

Attach 1 to 10 workspace files to an issue; the files and the optional comment are one history entry. Every path is checked before the first Redmine call.

**Parameters**:

- `issue_id` (number, required): Issue ID
- `file_paths` (string[], required): 1 to 10 paths under `/workspace`
- `notes` (string, optional): Comment saved with the files

`createIssue` takes the same `file_paths` parameter.

#### downloadAttachment

Save an attachment of the issue to `/workspace/.speedwave/redmine/<attachment_id>-<name>` and return its path, size and type. `attachment_id` must belong to `issue_id`.

**Parameters**:

- `issue_id` (number, required): Issue ID
- `attachment_id` (number, required): Attachment ID

#### deleteAttachment

Delete an attachment of the issue. `attachment_id` must belong to `issue_id`.

**Parameters**:

- `issue_id` (number, required): Issue ID
- `attachment_id` (number, required): Attachment ID

### Time Entry Operations

#### 7. listTimeEntries

List time entries with optional filters.

**Parameters**:

- `issue_id` (number, optional): Filter by issue
- `project_id` (string, optional): Filter by project. The configured project can be given as its number or its identifier.
- `user_id` (number, optional): Filter by user
- `from` (string, optional): From date (YYYY-MM-DD)
- `to` (string, optional): To date (YYYY-MM-DD)
- `limit` (number, optional): Max results (default 25)

#### 8. createTimeEntry

Log time on an issue or project.

**Parameters**:

- `hours` (number, required): Hours spent
- `issue_id` (number, optional): Issue ID (if not project-level)
- `project_id` (string, optional): Project ID (if not issue-level). The configured project can be given as its number or its identifier.
- `activity_id` (number, optional): Activity ID
- `comments` (string, optional): Time entry comments
- `spent_on` (string, optional): Date (YYYY-MM-DD, default today)

#### 9. updateTimeEntry

Update an existing time entry.

**Parameters**:

- `time_entry_id` (number, required): Time entry ID
- `hours` (number, optional): Updated hours
- `activity_id` (number, optional): Updated activity
- `comments` (string, optional): Updated comments

### Journal Operations

#### 10. listJournals

List all journals (comments/updates) for an issue.

**Parameters**:

- `issue_id` (number, required): Issue ID

#### 11. updateJournal

Update an existing journal entry.

**Parameters**:

- `issue_id` (number, required): Issue ID
- `journal_id` (number, required): Journal ID
- `notes` (string, required): Updated notes (Textile markup)

#### 12. deleteJournal

Delete a journal entry.

**Parameters**:

- `issue_id` (number, required): Issue ID
- `journal_id` (number, required): Journal ID to delete

### User Operations

#### 13. listUsers

List users (optionally filtered by project membership).

**Parameters**:

- `project_id` (string, optional): Filter by project membership. The configured project can be given as its number or its identifier.

#### 14. resolveUser

Resolve user identifier to user ID.

**Parameters**:

- `identifier` (string, required): User identifier ('me', user ID, or username)

**Returns**: `{ user_id: number | null }`

#### 15. getMappings

Get project-specific Redmine ID mappings.

**Returns**:

```json
{
  "status_new": 1,
  "status_in_progress": 2,
  "status_resolved": 3,
  "priority_normal": 4,
  "priority_high": 5,
  "tracker_bug": 1,
  "tracker_feature": 2,
  "activity_development": 9,
  "activity_testing": 10,
  ...
}
```

### Project Operations

#### listProjectIds

List project IDs with optional filters. Returns only IDs for efficiency. If this
Redmine integration is scoped to a single project, this always returns just that
one project regardless of `limit`/`offset`.

**Parameters**:

- `status` (string, optional): `active`, `closed`, `archived`, or `all`
- `limit` (number, optional): Max results (default 100)
- `offset` (number, optional): Pagination offset

#### getProjectFull

Get complete project data including trackers, categories, and modules. No
truncation. If scoped to a single project, requesting a different `project_id`
fails with a scope error.

**Parameters**:

- `project_id` (string or number, required): Project ID or identifier, obtained from `listProjectIds` or `searchProjectIds`. The configured project can be given as its number or its identifier.
- `include` (array, optional): `trackers`, `issue_categories`, `enabled_modules`, `time_entry_activities`, `issue_custom_fields`

#### searchProjectIds

Search projects by name, identifier, or description. Returns matching IDs only.
If scoped to a single project, only that project is searched.

**Parameters**:

- `query` (string, required): Search query
- `limit` (number, optional): Max results (default 25)

#### listVersions

List a project's versions (target versions, e.g. a milestone or a planning
week) in every status, including versions shared from other projects. A version's
`id` is the `fixed_version_id` that `createIssue`, `updateIssue`, and
`listIssueIds` take; Redmine assigns only versions whose `status` is `open`.
If scoped to a single project, another project fails with a scope error.

**Parameters**:

- `project_id` (string or number, optional): Project ID or identifier; defaults to the configured project. The configured project can be given as its number or its identifier.

**Returns**: `{ versions: [{ id, project, name, description, status, due_date, sharing, wiki_page_title, custom_fields, created_on, updated_on }], total_count }`

### Category Operations

Issue categories belong to one project and are addressed by ID. `listCategories` and `createCategory` take a `project_id` (default: the configured project; another project fails with a scope error when scoped). `getCategory`, `updateCategory` and `deleteCategory` take only the category ID and do not check its project against the configured one. Creating, changing and deleting need the Redmine permission "Manage issue categories" (`manage_categories`) in the project; a 403 says so.

#### listCategories

**Parameters**: `project_id` (string or number, optional). The configured project can be given as its number or its identifier.

**Returns**: `{ categories: [{ id, project, name, assigned_to }], total_count }`; `assigned_to` is the default assignee and absent when none is set.

#### getCategory

**Parameters**: `category_id` (number, required)

**Returns**: `{ id, project, name, assigned_to }`

#### createCategory

**Parameters**:

- `project_id` (string or number, optional): defaults to the configured project. The configured project can be given as its number or its identifier.
- `name` (string, required): unique within the project
- `assigned_to_id` (number, optional): default assignee for issues in the category

**Returns**: the created category.

#### updateCategory

**Parameters**:

- `category_id` (number, required)
- `name` (string, optional)
- `assigned_to_id` (number or null, optional): `null` clears the default assignee

At least one of `name` and `assigned_to_id` is required. **Returns**: `{ success: true }`

#### deleteCategory

Irreversible. Issues in the category lose their category unless `reassign_to_id` names another category of the same project.

**Parameters**:

- `category_id` (number, required)
- `reassign_to_id` (number, optional)

**Returns**: `{ success: true }`

### Relation Operations

#### listRelations, createRelation, deleteRelation

List, create, and delete relations (`relates`, `blocks`, `precedes`, etc.)
between issues. See `getIssueFull`'s `relations` include for reading relations
inline on an issue.

### Identity Operations

#### getCurrentUser

Get the current authenticated user's profile as a flat object. Use this to
resolve `'me'` for tools that only accept a numeric or username assignee.
Redmine returns the account's `api_key` to its owner; the worker copies only the
profile fields (`id`, `login`, `firstname`, `lastname`, `mail`, `created_on`,
`updated_on`), so the key never reaches the model. `listUsers` applies the same
projection (membership rows carry only `id` and `name`).

## File Structure

```
redmine/
├── package.json              # Dependencies (express, cors, axios)
├── tsconfig.json             # TypeScript config (ES2022, NodeNext)
├── Dockerfile                # Multi-stage build (Alpine, port 3003)
├── README.md                 # This file
├── src/
│   ├── index.ts              # Main server (739 LOC)
│   ├── client.ts             # Redmine API client (488 LOC)
│   └── mcp/                  # MCP infrastructure (702 LOC)
│       ├── index.ts          # Module exports
│       ├── types.ts          # MCP protocol types (152 LOC)
│       ├── jsonrpc.ts        # JSON-RPC 2.0 handler (190 LOC)
│       ├── security.ts       # Security (origin validation, rate limiting) (173 LOC)
│       ├── session.ts        # Session management (85 LOC)
│       └── sse.ts            # Streamable HTTP/SSE (93 LOC)
└── dist/                     # Compiled JavaScript
```

**Total**: 1,929 lines of TypeScript

## Development

### Build

```bash
cd /workspace/core/runtime/speedwave/mcp-servers/redmine
npm install
npm run build
```

### Run Locally

```bash
# Set environment variables
export PORT=3003
export TOKENS_DIR=/path/to/tokens
export PROJECT_CONFIG=/path/to/project.json

# Start server
npm start
```

### Test Health Endpoint

```bash
curl http://localhost:3003/health
```

**Expected**:

```json
{
  "status": "ok",
  "service": "mcp-redmine",
  "version": "0.55.0",
  "tools": ["listIssues", "showIssue", ...]
}
```

### Test MCP Endpoint

```bash
curl -X POST http://localhost:3003/ \
  -H "Content-Type: application/json" \
  -d '{
    "jsonrpc": "2.0",
    "method": "tools/list",
    "id": 1
  }'
```

## Docker Build

```bash
cd /workspace/core/runtime/speedwave/mcp-servers
docker build -f redmine/Dockerfile -t speedwave/mcp-redmine:0.55.0 .
```

## Dependencies

- **express** ^4.18.2 - HTTP server
- **cors** ^2.8.5 - CORS middleware
- **axios** ^1.6.0 - HTTP client (Redmine REST API)
- **typescript** ^5.3.0 - TypeScript compiler

## Configuration Files

### /tokens/api_key

```
YOUR_REDMINE_API_KEY_HERE
```

### /project/project.json

```json
{
  "redmine": {
    "url": "https://redmine.example.com",
    "mappings": {
      "status_new": 1,
      "status_in_progress": 2,
      "status_resolved": 3,
      "status_feedback": 4,
      "status_closed": 5,
      "status_rejected": 6,
      "priority_low": 3,
      "priority_normal": 4,
      "priority_high": 5,
      "priority_urgent": 6,
      "priority_immediate": 7,
      "tracker_bug": 1,
      "tracker_feature": 2,
      "tracker_task": 3,
      "tracker_support": 4,
      "activity_design": 8,
      "activity_development": 9,
      "activity_testing": 10,
      "activity_documentation": 11,
      "activity_support": 12,
      "activity_management": 13,
      "activity_devops": 14,
      "activity_review": 15
    }
  }
}
```

## Error Handling

All tools return structured errors:

**Success**:

```json
{
  "content": [
    {
      "type": "text",
      "text": "{\"issue\":{\"id\":123,...}}"
    }
  ]
}
```

**Error**:

```json
{
  "content": [
    {
      "type": "text",
      "text": "Authentication failed. Check your Redmine API key."
    }
  ],
  "isError": true
}
```

**Error Messages**:

- `Authentication failed. Check your Redmine API key.` (HTTP 401)
- `Permission denied.` (HTTP 403)
- `Resource not found.` (HTTP 404)
- `Validation error: {...}` (HTTP 422)
- `Network error. Check your Redmine URL.` (connection failed)

## Security Features

1. **Token Isolation**: API key read from RO mount, never exposed in responses
2. **Input Validation**: Textile markup sanitization (XSS prevention)
3. **Origin Validation**: Only internal Docker network allowed (CVE-SPEED-001 fix)
4. **Rate Limiting**: 100 requests/minute per session
5. **Error Sanitization**: No internal details in error messages
6. **Session Management**: Cryptographic UUID v4 session IDs
7. **Retry Logic**: Exponential backoff (3 retries, 1s → 2s → 4s)

## Troubleshooting

### Token Not Found

```
Redmine not configured.
```

**Solution**: Mount token file to `/tokens/api_key` with chmod 600 and set the Redmine URL in `/tokens/config.json` (`host_url`) or the `REDMINE_URL` env var; the next tool call picks them up.

### Invalid Config

```
The Redmine config.json is not valid JSON.
```

**Solution**: Check `/tokens/config.json` is valid JSON; the next tool call reads it again

### Authentication Failed

```
Authentication failed. Check your Redmine API key.
```

**Solution**: Verify API key in Redmine (My account → API access key)

### Network Error

```
Network error. Check your Redmine URL.
```

**Solution**: Verify `redmine.url` in project.json is accessible

## License

Apache-2.0 — see [LICENSE](../../LICENSE) at the repository root.
