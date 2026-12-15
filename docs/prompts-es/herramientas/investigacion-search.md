# Buscar texto literal

[Índice](../README.md) · [Fuente](../../../crates/host/src/opencode.rs#L1501) · `search`

**Destinatario** — Investigador de OpenCode en el modo de lectura acotada.

## Descripción que recibe el modelo

Busca texto literal en un archivo UTF-8 dentro del alcance. Devuelve hasta cien líneas coincidentes.

**Campos obligatorios** — `path`, `query`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "search",
  "description": "Literal search within one scoped UTF-8 file, at most 100 matching lines.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "path": {
        "type": "string"
      },
      "query": {
        "type": "string"
      }
    },
    "required": [
      "path",
      "query"
    ],
    "additionalProperties": false
  }
}
```

</details>
