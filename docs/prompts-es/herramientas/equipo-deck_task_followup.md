# Continuar con el investigador

[Índice](../README.md) · [Fuente](../../../crates/host/src/native/mod.rs#L282) · `deck_task_followup`

**Destinatario** — Lead en el modo de investigación con un solo investigador. Esta variante tiene un contrato propio.

## Descripción que recibe el modelo

Inicia otro intento con el mismo responsable. Se requiere el último informe exacto ya evaluado.

**Campos obligatorios** — `task`, `attempt`, `report`, `prompt`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "type": "function",
  "name": "deck_task_followup",
  "description": "New attempt with the same task owner; requires exact latest treated report.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "task": {
        "type": "string"
      },
      "attempt": {
        "type": "string"
      },
      "report": {
        "type": "string"
      },
      "prompt": {
        "type": "string"
      }
    },
    "required": [
      "task",
      "attempt",
      "report",
      "prompt"
    ],
    "additionalProperties": false
  }
}
```

</details>
