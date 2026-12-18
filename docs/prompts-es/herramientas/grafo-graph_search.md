# Buscar símbolos

[Índice](../README.md) · [Fuente](../../../crates/host/src/cbm_management.rs#L35) · `graph_search`

**Destinatario** — Investigador con el grafo preparado y autorizado para el alcance de la tarea.

## Descripción que recibe el modelo

Busca símbolos en el alcance exacto de las fuentes preparadas y autorizadas actualmente. Si el resultado indica expresamente que el índice está desactualizado o no disponible, se permiten las lecturas admitidas dentro del alcance.

**Campos obligatorios** — `name_pattern`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "graph_search",
  "description": "Search symbols in the exact prepared, currently authorized source scope; explicit unavailable/stale results permit admitted scoped reads.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "name_pattern": {
        "type": "string"
      },
      "offset": {
        "type": "integer"
      },
      "limit": {
        "type": "integer"
      }
    },
    "required": [
      "name_pattern"
    ],
    "additionalProperties": false
  }
}
```

</details>
