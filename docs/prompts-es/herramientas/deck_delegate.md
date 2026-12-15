# Delegar una tarea

[Índice](../README.md) · [Fuente](../../../crates/host/src/session_mcp/inventory.rs#L53) · `deck_delegate`

**Destinatario** — Lead en una sesión de equipo de Deck.

## Descripción que recibe el modelo

Asigna una investigación sustancial, un diseño, una implementación o una revisión independiente a un especialista configurado en Deck. Para tareas nuevas, indica agent y task. Para continuar, usa continueTaskId y el responsable registrado. Usa commandId solo al replantear dependencias.

**Campos obligatorios** — `agent`, `task`

## Instrucciones adicionales del esquema

- `continuity` usa la continuidad automática por defecto. Usa `fresh` para comenzar un historial nuevo.
- `continuityJustification` es obligatorio al forzar la continuidad nativa. Se aplica la política vigente al iniciar el intento.
- `commandId` solo se exige para replantear dependencias. Omítelo en delegaciones y continuaciones normales. Para reintentar un replanteamiento, reutiliza el identificador y los argumentos.
- Si se publica una lista de roles, el campo `agent` anuncia sus identificadores o indica que no hay miembros asignados para tareas nuevas. La restricción se aplica a las tareas nuevas. La continuación conserva al responsable.
- [Antigravity recibe un esquema abreviado](../../../crates/host/src/agy.rs#L45). Si falta una descripción de `agent`, el texto indica que se use el identificador del rol configurado para una tarea nueva y el responsable registrado para continuar. Deck valida los argumentos completos en el host.

[Dependencias](../../../crates/host/assets/session-dependency-schema.json) · [Campos de tarea](../../../crates/host/assets/session-task-schemas.json) · [Composición de la lista](../../../crates/host/src/session_mcp/inventory.rs#L84)

<details>
<summary>Textos variables originales de agent</summary>

```text
No members assigned for new tasks.
New task role IDs: {}.
Configured role ID for new tasks or recorded owner for continuations.
```

</details>

<details>
<summary>Descripción original y esquema base de Deck</summary>

```json
{
  "name": "deck_delegate",
  "description": "Assign substantive investigation, design, implementation, or independent review to a configured Deck specialist. For new tasks, supply agent and task. Continue with continueTaskId and recorded owner. Use commandId only for dependency replans.",
  "inputSchema": {
    "type": "object",
    "properties": {
      "agent": {
        "type": "string"
      },
      "task": {
        "type": "string"
      },
      "continueTaskId": {
        "type": "string"
      },
      "continuity": {
        "enum": [
          "auto",
          "fresh",
          "native"
        ]
      },
      "continuityJustification": {
        "type": "string",
        "minLength": 1,
        "maxLength": 512
      },
      "acceptance": {
        "type": "object",
        "additionalProperties": false,
        "required": [
          "items"
        ],
        "properties": {
          "items": {
            "type": "array",
            "maxItems": 32,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": [
                "id",
                "text"
              ],
              "properties": {
                "id": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 64,
                  "pattern": "^[A-Za-z0-9][A-Za-z0-9._:-]*$"
                },
                "text": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 1024
                }
              }
            }
          },
          "refs": {
            "type": "array",
            "maxItems": 16,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": [
                "path"
              ],
              "properties": {
                "path": {
                  "type": "string",
                  "maxLength": 512
                },
                "anchor": {
                  "type": "string",
                  "maxLength": 128
                }
              }
            }
          }
        }
      },
      "dependsOn": {
        "type": "array",
        "maxItems": 16,
        "uniqueItems": true,
        "items": {
          "type": "string",
          "minLength": 1,
          "maxLength": 128,
          "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
        }
      },
      "action": {
        "type": "string",
        "minLength": 1,
        "maxLength": 160,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
      },
      "commandId": {
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$",
        "description": "Stable identity required only for replan. Omit for ordinary delegation and continuation. For a replan retry, reuse the same ID and arguments."
      },
      "replan": {
        "type": "object",
        "additionalProperties": false,
        "required": [
          "promptId",
          "note"
        ],
        "properties": {
          "promptId": {
            "type": "string",
            "minLength": 1,
            "maxLength": 128,
            "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
          },
          "note": {
            "type": "string",
            "minLength": 1,
            "maxLength": 512,
            "pattern": "^(?![\\s\\S]*[\\u0000-\\u0008\\u000b-\\u001f\\u007f])[\\s\\S]*\\S[\\s\\S]*$"
          }
        }
      },
      "findings": {
        "type": "object",
        "additionalProperties": false,
        "required": [
          "items"
        ],
        "properties": {
          "mode": {
            "enum": [
              "merge",
              "replace"
            ]
          },
          "items": {
            "type": "array",
            "maxItems": 128,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": [
                "id",
                "state",
                "text"
              ],
              "properties": {
                "id": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 64,
                  "pattern": "^[A-Za-z0-9][A-Za-z0-9._:-]*$"
                },
                "state": {
                  "enum": [
                    "open",
                    "blocker",
                    "resolved",
                    "wontfix"
                  ]
                },
                "severity": {
                  "enum": [
                    "blocker",
                    "major",
                    "minor",
                    "info"
                  ]
                },
                "text": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 1024
                },
                "resolution": {
                  "type": "string",
                  "minLength": 1,
                  "maxLength": 512
                },
                "evidenceSeqs": {
                  "type": "array",
                  "minItems": 1,
                  "maxItems": 16,
                  "uniqueItems": true,
                  "items": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 9007199254740991
                  }
                },
                "source": {
                  "type": "object",
                  "additionalProperties": false,
                  "required": [
                    "taskId",
                    "attempt"
                  ],
                  "properties": {
                    "taskId": {
                      "type": "string",
                      "minLength": 1,
                      "maxLength": 128
                    },
                    "attempt": {
                      "type": "integer",
                      "minimum": 1
                    },
                    "findingId": {
                      "type": "string",
                      "minLength": 1,
                      "maxLength": 64,
                      "pattern": "^[A-Za-z0-9][A-Za-z0-9._:-]*$"
                    }
                  }
                }
              }
            }
          }
        }
      },
      "sourceTasks": {
        "type": "array",
        "maxItems": 8,
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "taskId",
            "attempt"
          ],
          "properties": {
            "taskId": {
              "type": "string",
              "minLength": 1,
              "maxLength": 128
            },
            "attempt": {
              "type": "integer",
              "minimum": 1
            }
          }
        }
      }
    },
    "required": [
      "agent",
      "task"
    ],
    "dependentRequired": {
      "replan": [
        "commandId",
        "continueTaskId"
      ],
      "commandId": [
        "replan"
      ]
    }
  }
}
```

</details>
