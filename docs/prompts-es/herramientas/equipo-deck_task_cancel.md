# Pedir la interrupción de un intento

[Índice](../README.md) · [Fuente](../../../crates/host/src/native/mod.rs#L283) · `deck_task_cancel`

**Destinatario** — Lead en el modo de investigación con un solo investigador. Esta variante tiene un contrato propio.

## Descripción que recibe el modelo

Solicita cancelar un intento exacto a tu cargo. La solicitud no confirma que haya terminado.

**Campos obligatorios** — `task`, `attempt`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "type": "function",
  "name": "deck_task_cancel",
  "description": "Request cancellation of an exact owned attempt; request is not settlement.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "task": {
        "type": "string"
      },
      "attempt": {
        "type": "string"
      }
    },
    "required": [
      "task",
      "attempt"
    ],
    "additionalProperties": false
  }
}
```

</details>
