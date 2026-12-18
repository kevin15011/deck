# Inspeccionar el árbol de trabajo

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L111) · `deck_git_inspect`

**Destinatario** — Cuando Deck asigna un árbol de trabajo de Git al contexto de herramientas.

## Descripción que recibe el modelo

Inspecciona el estado actual de Git en el árbol de trabajo asignado. Devuelve la rama y el estado, incluidos los archivos sin seguimiento, estadísticas de los cambios preparados y sin preparar, y hasta diez commits recientes de HEAD. Vuelve a consultar para detectar cambios.

**Campos obligatorios** — Ninguno en el esquema base.

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_git_inspect",
  "description": "Inspect the current Git state of your assigned worktree. Returns branch and status including untracked files, staged and unstaged diff statistics, and up to ten recent HEAD commits. Call again to observe new changes.",
  "inputSchema": {
    "type": "object",
    "properties": {},
    "additionalProperties": false
  },
  "annotations": {
    "readOnlyHint": true,
    "destructiveHint": false,
    "openWorldHint": false
  }
}
```

</details>
