# Arquitectura de CodexKeep

CodexKeep mantiene de una a seis conversaciones de Codex en una ventana de Windows. El ejecutable nativo usa Rust, Win32 y GDI. La [referencia WPF](../CodexMatrix-1.2/README.md) y el [host híbrido](../Rust/Next/Host/Program.cs) se conservan para comparar comportamiento durante la migración. El ejecutable nativo se compila con Cargo y funciona sin .NET.

## Del cuadro a la conversación

La [ventana](../Rust/Next/native.rs) captura acciones de teclado y ratón y dibuja el [historial](../Rust/Next/history.rs). El [bucle de eventos](../Rust/Next/engine/watch.rs) recibe las acciones y las actualizaciones de cada perfil. Las consultas a Codex ocurren fuera del hilo de interfaz.

Cada perfil tiene un trabajador que se comunica con un proceso de Codex App Server por entrada y salida estándar. El [cliente del protocolo](../Rust/Next/engine/reader.rs) identifica cada solicitud y espera la respuesta correspondiente. El protocolo es experimental. La ventana oficial de Codex y CodexKeep pueden actualizarse en momentos distintos.

El [control de identidad](../Rust/Next/engine/sync.rs) verifica el usuario y el espacio de trabajo antes y después de consultar los hilos. Cada cuadro comienza con cuatro turnos recientes como máximo. La acción **Cargar anteriores** amplía solo el cuadro solicitado hasta 25 turnos. La comprobación de entregas utiliza los últimos cuatro para que ampliar el historial no altere las decisiones de envío. Una desconexión conserva el historial visible y espacia los reintentos de lectura. Un cambio de identidad oculta los mensajes y la cuota del perfil afectado.

La [cuota disponible](../Rust/Next/engine/limits.rs) pertenece a la cuenta. Con una cuenta se muestra en el encabezado. Con varias se repite en cada cuadro de la cuenta correspondiente. Dos cuadros del mismo perfil comparten ese límite.

## Selección de conversaciones

El [selector Win32](../Rust/Next/engine/picker.rs) consulta el [catálogo de Codex](../Rust/Next/engine/catalog.rs) desde el trabajador de la cuenta elegida. Cada consulta lleva un número de solicitud para descartar respuestas de ventanas anteriores. El selector invalida los resultados al editar el texto o cambiar de perfil. Al elegir un hilo se vuelve a leer su identificador y se comprueba la identidad antes y después de la consulta.

La [creación de chats](../Rust/Next/engine/create.rs) usa el perfil seleccionado y la carpeta elegida en el [diálogo de Windows](../Rust/Next/engine/folder.rs). Tras verificar la identidad, solicita un hilo persistente y comprueba que esté vacío, corresponda a la carpeta y tenga un identificador válido distinto de los del perfil. Asigna un título para que Codex lo conserve antes del primer turno. Después libera la suscripción, comprueba que el proceso ya no tenga cargado el hilo y vuelve a leerlo. Solo incorpora el cuadro si coinciden identidad, identificador, carpeta y título. Un fallo interrumpe la operación sin repetir las escrituras.

El cambio de cuadros se guarda antes de actualizar los lectores. Se conserva la asociación por cuenta e hilo al incorporar conversaciones a un perfil anterior en la lista. Los resultados de una lectura con la lista antigua de hilos se descartan. La aplicación conserva hasta 20 retiros para deshacer. Si un retiro sale de esa lista, su borrador y su nota siguen disponibles al volver a seleccionar el hilo.

## Contexto Git

El [lector local](../Rust/Next/engine/repo.rs) busca el marcador `.git` desde la carpeta seleccionada y lee `HEAD` con un límite de 4 KiB por archivo. Reconoce referencias a ramas y hashes completos, además de archivos de enlace convencionales de worktrees y submódulos. No comprueba la existencia de objetos ni la unicidad del prefijo del hash.

El [monitor](../Rust/Next/engine/branches.rs) agrupa las carpetas de los cuadros visibles y verificados. Ejecuta como máximo una exploración simultánea fuera del hilo de interfaz y de los lectores de Codex. Compara las raíces de las copias de trabajo y descarta los resultados si cambian las rutas o los cuadros. Solo las carpetas seleccionadas se conservan entre sesiones. El indicador de rama se reconstruye al abrir.

## Orden y destino de los mensajes

El orden visible se guarda como una permutación de los cuadros importados. Las acciones del usuario se traducen de la posición visible al cuadro de origen. Las respuestas de Codex se asocian por perfil e hilo, incluso si el usuario movió el cuadro mientras esperaba una respuesta.

El cliente valida el orden al abrir el archivo cifrado. Los espacios guardados antes de esta función usan el orden de importación. Al cambiar de hilo en un editor de Windows, se limpia el historial de deshacer del control para evitar que aparezca texto del chat anterior.

El mismo archivo conserva las posiciones de los cuadros retirados. Una operación de retiro o restauración modifica la vista después de guardar el cambio. El lector de cada perfil omite los hilos retirados en las siguientes consultas de historial. Deshacer restaura la posición del último cuadro retirado y reactiva la lectura. El cliente rechaza el retiro si hay un envío pendiente o un mensaje en cola.

## Del borrador a la confirmación

1. El [estado de la ventana](../Rust/Next/engine/desk.rs) asocia cada cuadro con el usuario, el espacio de trabajo y el hilo. Antes de enviar, comprueba el borrador y guarda un pendiente cifrado con un identificador nuevo y la referencia al turno anterior.
2. En el modo predeterminado, el [módulo de envío](../Rust/Next/engine/outbox.rs) verifica otra vez la identidad y el hilo y solicita una entrada en la cola de Codex. La aceptación de la cola solo confirma la recepción de la solicitud.
3. Las lecturas posteriores buscan el identificador del mensaje. Si Codex lo omite, la conciliación por contenido exige una solicitud aceptada, una referencia anterior todavía visible y una única coincidencia exacta posterior sin identificador.
4. Si el turno coincide, es el más reciente y terminó correctamente, el cliente comprueba que la cola de Codex esté vacía y que el turno completado siga siendo el último antes de enviar la instrucción adicional. Si no puede comprobarlo, recupera el borrador. Si se interrumpe la conexión, se reinicia la aplicación o el resultado es incierto, la instrucción adicional vuelve al borrador para revisión.

El [almacenamiento](../Rust/Next/engine/vault.rs) cifra el estado con DPAPI para el usuario de Windows. Un bloqueo exclusivo protege el archivo de trabajo. Cada actualización escribe un archivo temporal cifrado, lo sincroniza y sustituye el anterior. Si falla el guardado previo al envío, la solicitud queda bloqueada.

La comparación incluye el orden de los adjuntos y sus rutas. Si Codex convierte una imagen local y omite el identificador, el cliente conserva el envío para revisión. Cada solicitud en espera pertenece a la sesión que la originó. Una desconexión invalida las solicitudes que todavía no se habían enviado.

## Retiro de mensajes en espera

El [modo directo](../Rust/Next/engine/direct.rs) usa una conexión de escritura por turno. Comprueba el hilo, la cola, la identidad y la política heredada antes de solicitar el inicio. El [escritor](../Rust/Next/engine/writer.rs) correlaciona los eventos con la conexión, el hilo y el turno. Si falta el aviso final, consulta las cabeceras de los turnos recientes cada 15 segundos. Un resultado incierto requiere revisar el historial. El cliente nunca cambia automáticamente a la cola después de intentar un envío directo.

El [control de la cola](../Rust/Next/engine/withdraw.rs) recorre hasta ocho páginas y exige una respuesta completa sin filas ambiguas. Contrasta el identificador generado por el cliente con el de la entrada de Codex cuando está disponible. Revisa los cuatro turnos más recientes y vuelve a comprobar la identidad antes de solicitar el retiro. Solo una confirmación positiva de Codex permite devolver el mensaje automáticamente al borrador. El cliente no reintenta una eliminación incierta.

Al solicitar el retiro, la instrucción adicional que esperaba en CodexKeep vuelve al borrador. La recuperación manual requiere comprobar antes la conversación, ya que Codex puede omitir identificadores en el historial.

## Títulos locales y notas privadas

La [gestión de cuentas](../Rust/Next/engine/accounts.rs) verifica un perfil nuevo fuera del hilo de interfaz. El cambio se confirma sobre el estado actual del espacio cifrado. Los lectores anteriores se cierran antes de reiniciar la aplicación, sin volver a ejecutar la importación inicial. La clave de cada borrador incluye usuario, espacio de trabajo e hilo y se mantiene aunque cambie el número de cuenta.

Los [editores Win32](../Rust/Next/engine/details.rs) utilizan [recursos de diálogo](../Rust/Next/engine/details.rc) compilados con el SDK de Windows. El bucle principal sigue procesando las actualizaciones de las cuentas mientras el usuario edita. Si se detecta otra identidad, se cierra el editor del perfil afectado.

Al guardar, el título y la nota se asocian al usuario, el espacio de trabajo y el hilo en el mismo archivo cifrado. La vista de conversación recibe el título y un indicador de existencia de la nota. El texto de la nota se muestra solo al abrir su editor. Ambos campos quedan fuera de los parámetros de envío a Codex.

## Cómo comprobarlo

Consulta las [instrucciones del motor](../Rust/Next/engine/README.md) para compilar, ejecutar pruebas locales y distinguir los modos de lectura de los envíos reales. El [observador de estabilidad](../Rust/Next/engine/soak.rs) mide la continuidad de seis hilos en reposo. Los envíos y la convivencia de varias cuentas reales requieren validaciones separadas. Los [límites de seguridad](../SECURITY.md) detallan qué datos permanecen fuera del archivo cifrado.
