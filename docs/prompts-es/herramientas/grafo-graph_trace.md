# Rastrear llamadas directas

[Índice](../README.md) · [Fuente](../../../crates/host/src/cbm_management.rs#L36) · `graph_trace`

**Destinatario** — Investigador con el grafo preparado y autorizado para el alcance de la tarea.

## Descripción que recibe el modelo

Rastrea qué funciones llaman directamente a una función conocida o a cuáles llama esta en la generación preparada y autorizada.

**Campos obligatorios** — `function_name`, `direction`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "graph_trace",
  "description": "Trace direct inbound callers or outbound callees of one known function in the authorized prepared generation.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "function_name": {
        "type": "string"
      },
      "direction": {
        "enum": [
          "inbound",
          "outbound"
        ]
      }
    },
    "required": [
      "function_name",
      "direction"
    ],
    "additionalProperties": false
  }
}
```

</details>
