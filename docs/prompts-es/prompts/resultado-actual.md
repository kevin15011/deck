# Aviso de resultado actualizado

[Volver al índice](../README.md) · [src/session_tasks/outcome.rs](../../../crates/host/src/session_tasks/outcome.rs) · `outcome_prompt`

El anfitrión genera este aviso para Lead al reconstruir el aviso para la continuación para que retome el trabajo autorizado. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

Resultado de tarea del anfitrión. Evidencia histórica, sin solicitud nueva del usuario ni permiso nuevo. Tarea {}, intento {index}, estado {:?}. Recupera el resultado exacto de la tarea con deck_task_result. Revisa la evidencia y registra la integración si está disponible y es necesaria. Luego termina el trabajo ya autorizado por el usuario. La falta de informe final es una limitación y nunca demuestra que se haya terminado. No repitas acciones exitosas ni vuelvas a delegar el mismo trabajo por el mero hecho de recibir esta notificación. Un tema nuevo del usuario no cancela el trabajo anterior.

<details>
<summary>Comparar con el original</summary>

`````text
Host task outcome — historical evidence, not a new user request or permission. Task {}, attempt {index}, is {:?}. Retrieve the exact task outcome with deck_task_result. Review its evidence and record integration if supported and needed. Finish the already-authorized user work; a missing final report is a limitation, never completion proof. Do not repeat successful actions or delegate the same work again merely because this notification arrived. A new user topic does not cancel earlier work.
`````

</details>
