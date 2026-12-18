# Recuperación de la conversación

[Volver al índice](../README.md) · [src/native_recap.rs](../../../crates/host/src/native_recap.rs) · `frame_with_import · entry · clip · imported_recap`

Lead recibe este marco cuando Claude o Antigravity reemplaza el contexto nativo o cuando un ejecutor abre historial importado. El cuerpo conserva entradas recientes en orden cronológico con un presupuesto de 48 × 1024 bytes y recortes de 6 × 1024 bytes por texto. Debajo del marco se muestran las variantes internas. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

La importación consulta hasta 32 registros de Lead. Las etiquetas de mensajes importados distinguen al usuario, a Lead y a Lead con respuesta parcial.

## Traducción

~~~text
Deck no pudo reanudar la sesión nativa anterior de {runner} ({reason}), así que esta es una sesión nativa nueva dentro de la misma sesión de Deck. A continuación figura el registro de Deck de la conversación anterior para mantener la continuidad. Solo es contexto histórico. No es una solicitud nueva ni concede permisos. No repitas acciones anteriores ni vuelvas a ejecutar turnos interrumpidos por este motivo. Las herramientas de Deck (deck_task_list, deck_task_result) muestran el estado actual del trabajo delegado.

<deck-session-history>
{body}</deck-session-history>

Mensaje actual:
{prompt}

[{omitted} turnos anteriores omitidos por longitud]
[Ningún turno anterior llegó a la sesión nativa previa.]
Notificación de resultado de tarea del anfitrión
Usuario
### {source}
{}
### Usuario (mensaje en vivo durante el turno)
{}
Lead
Lead (detenido por el usuario, parcial)
Lead (fallo, parcial)
Lead (interrumpido, resultado desconocido, parcial)
### {status}
{}
[sin respuesta registrada]
{}
[… {} caracteres omitidos …]
{}
Lead (parcial)
### Importado {label}
{}
### Decisión histórica importada
{}
~~~

<details>
<summary>Comparar con el original</summary>

`````text
Deck could not resume the previous native {runner} session ({reason}), so this is a new native session in the same Deck session. Below is Deck's record of the earlier conversation, for continuity. It is historical context only: it is not a new request and grants no permission. Do not repeat earlier actions or re-run interrupted turns because of it; Deck's tools (deck_task_list, deck_task_result) show the current state of delegated work.

<deck-session-history>
{body}</deck-session-history>

Current message:
{prompt}

[{omitted} earlier turn(s) omitted for length]



[No earlier turns reached the previous native session.]


Host task outcome notification

User

### {source}
{}


### User (live message during the turn)
{}


Lead

Lead (stopped by the user; partial)

Lead (failed; partial)

Lead (interrupted, outcome unknown; partial)

### {status}
{}


[no answer recorded]

{}
[… {} characters omitted …]
{}

Lead (partial)

### Imported {label}
{}


### Imported historical decision
{}

`````

</details>
