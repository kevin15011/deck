# Delegar una investigación acotada

[Índice](../README.md) · [Fuente](../../../crates/host/src/native/mod.rs#L279) · `deck_delegate`

**Destinatario** — Lead en el modo de investigación con un solo investigador. Esta variante tiene un contrato propio.

## Descripción que recibe el modelo

Delega una investigación de solo lectura al investigador admitido. Devuelve la tarea y el intento persistentes. Puede haber como máximo un agente hijo en ejecución.

**Campos obligatorios** — `prompt`, `scope`, `acceptance`

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "type": "function",
  "name": "deck_delegate",
  "description": "Delegate one read-only investigation to the admitted Investigator. Return durable task and attempt. At most one live child.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "prompt": {
        "type": "string"
      },
      "scope": {
        "type": "array",
        "items": {
          "type": "string"
        }
      },
      "acceptance": {
        "type": "string"
      }
    },
    "required": [
      "prompt",
      "scope",
      "acceptance"
    ],
    "additionalProperties": false
  }
}
```

</details>
