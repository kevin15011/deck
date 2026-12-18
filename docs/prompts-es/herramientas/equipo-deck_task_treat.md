# Evaluar el informe del investigador

[Índice](../README.md) · [Fuente](../../../crates/host/src/native/mod.rs#L281) · `deck_task_treat`

**Destinatario** — Lead en el modo de investigación con un solo investigador. Esta variante tiene un contrato propio.

## Descripción que recibe el modelo

Registra explícitamente una decisión sobre la huella exacta del último informe. Adoptarlo no equivale a verificarlo de forma independiente.

**Campos obligatorios** — `task`, `attempt`, `report`, `disposition`, `reason`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "type": "function",
  "name": "deck_task_treat",
  "description": "Explicitly treat latest exact report digest. Adoption is not independent verification.",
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
      "disposition": {
        "type": "string",
        "enum": [
          "adopted",
          "rejected",
          "followup_required"
        ]
      },
      "reason": {
        "type": "string"
      }
    },
    "required": [
      "task",
      "attempt",
      "report",
      "disposition",
      "reason"
    ],
    "additionalProperties": false
  }
}
```

</details>
