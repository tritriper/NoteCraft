# 2026-12-09 — MCP client name from the request's `_meta` (spec gate-2.4)

The MCP actor's name now comes from `params._meta["io.modelcontextprotocol/clientInfo"].name` on each request (revision 2026-07-28), else from the `clientInfo` of the client's `initialize`, else there is none (SPEC §5.0.2). `params.clientInfo` and `params._meta.clientInfo`, which no revision defines, are no longer read.
