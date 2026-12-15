# Consultar decisiones

[Índice](../README.md) · [Fuente](../../../crates/host/assets/session-decision-tools.json#L99) · `deck_decision_list`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Lee decisiones sin resolver y una parte acotada del historial de decisiones cerradas. La lectura no confirma recepción ni resuelve nada.

**Campos obligatorios** — Ninguno en el esquema base.

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_decision_list",
  "description": "Read unresolved decisions and bounded terminal history. Read-only; no acknowledgement or resolution.",
  "inputSchema": {
    "type": "object",
    "additionalProperties": false,
    "properties": {}
  }
}
```

</details>
