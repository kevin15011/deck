# Aviso de resultado en cola

[Volver al índice](../README.md) · [src/session_tasks/outcome.rs](../../../crates/host/src/session_tasks/outcome.rs) · `enqueue_task_outcome`

El anfitrión genera este aviso para Lead al encolar el resultado para que retome el trabajo autorizado. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

Resultado de tarea del anfitrión. Evidencia histórica, sin solicitud nueva del usuario ni permiso nuevo. Tarea {}, intento {}, estado {:?}. Recupera su resultado exacto con deck_task_result. Revisa el informe y registra la integración si está disponible y es necesaria. Luego termina el trabajo ya autorizado por el usuario. La falta de informe final es una limitación y nunca demuestra que se haya terminado. No repitas acciones exitosas ni vuelvas a delegar el mismo trabajo por el mero hecho de recibir esta notificación. Un tema nuevo del usuario no cancela el trabajo anterior.

<details>
<summary>Comparar con el original</summary>

`````text
Host task outcome — historical evidence, not a new user request or permission. Task {}, attempt {}, is {:?}. Retrieve its exact outcome with deck_task_result. Review the report and record integration if supported and needed, then finish the already-authorized user work. A missing final report is a limitation, never proof of completion. Do not repeat successful actions or delegate this same work again merely because this notification arrived. A new user topic does not cancel earlier work.
`````

</details>
