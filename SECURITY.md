# Seguridad y privacidad

Este documento describe el [ejecutable nativo de CodexKeep](Rust/Next/engine/README.md) para Windows. La referencia WPF y el host híbrido usan perfiles propios. El motor nativo sigue en pruebas y la validación simultánea con varias cuentas reales está pendiente.

## Datos locales

- El [archivo de trabajo](Rust/Next/engine/vault.rs) se guarda en `%LOCALAPPDATA%\CodexKeep\Native\workspace.dpapi`. Incluye configuración de perfiles, identificadores de hilos, títulos de origen o extractos de la primera línea, rutas de carpetas y repositorios, orden y estado de los cuadros, títulos locales, notas privadas, borradores, instrucciones en cola y envíos pendientes. DPAPI protege el archivo para el usuario actual de Windows. Un proceso que se ejecute con la misma identidad puede acceder a los datos. El contenido también existe en memoria mientras se usa la aplicación.
- Codex administra la autenticación y los historiales. CodexKeep consulta los mensajes recientes mediante un [proceso local de Codex](Rust/Next/engine/reader.rs). Utiliza una instalación de confianza y verifica qué ejecutable resuelve el [lanzador](Rust/Next/Start-CodexKeep.ps1).
- El archivo de importación permanece en su ubicación original. Puede contener identificadores de cuenta, espacios de trabajo, rutas e hilos en texto claro. Guárdalo fuera del repositorio y de las carpetas compartidas. Evita incluir claves, contraseñas o tokens.

El indicador de rama lee metadatos locales de Git. No inicia procesos de Git ni consulta remotos. Las rutas manuales se guardan cifradas por cuenta e hilo y no se añaden a las instrucciones enviadas a Codex.

## Historial y enlaces

El texto que copies sale del almacenamiento cifrado y queda disponible en el portapapeles de Windows. La apertura de enlaces requiere confirmación. Solo se admiten direcciones HTTP o HTTPS sin credenciales, con nombres de dominio en ASCII o IDNA y caracteres internacionales codificados en la ruta. Revisa el destino antes de aceptar. La validación del formato no determina la fiabilidad del sitio.

## Archivos y capturas

Al adjuntar archivos existentes se guardan referencias locales. Los originales conservan su protección y pueden cambiar antes del envío. Las rutas de documentos forman parte del texto que recibe Codex. Comprueba el contenido y el destino antes de enviar.

Las imágenes pegadas se conservan como archivos cifrados con DPAPI en `%LOCALAPPDATA%/CodexKeep/Native/Paste`. Cada captura usa un identificador propio que se comprueba al descifrarla. La imagen se procesa en memoria al preparar el envío. La protección local no cubre el portapapeles de Windows ni las copias gestionadas por Codex. Los archivos cifrados permanecen en la carpeta tras quitar el adjunto o enviarlo. Borrarlos manualmente puede impedir recuperar un borrador.

## Cuentas y envíos

Elige solo directorios de confianza. Al verificar una cuenta, CodexKeep inicia el servidor de Codex con el perfil seleccionado, cuya configuración se aplica al proceso. La aplicación contrasta la identidad dos veces antes de ofrecer el alta. Los perfiles personalizados requieren directorios separados. CodexKeep asigna `CODEX_HOME` al proceso correspondiente y [comprueba la identidad](Rust/Next/engine/sync.rs) durante la lectura y [antes del envío](Rust/Next/engine/outbox.rs). Los perfiles comparten la identidad de Windows y el archivo cifrado. Para aislar a personas distintas, usa cuentas de Windows separadas.

En el modo `--keep`, pulsar Enter puede consumir cuota y ejecutar herramientas con los permisos de Codex. Verifica el hilo, la cuenta y el proyecto. Para explorar la interfaz sin envíos usa `--demo` o `--demo-multi`.

Al confirmar una carpeta se solicita a Codex un chat persistente asociado a esa ruta. El título inicial incluye el nombre de la carpeta y es visible en Codex. Si la operación falla después de crear el chat, búscalo antes de repetir la acción.

El modo directo experimental conserva las políticas heredadas y exige revisión por el usuario, aprobación bajo petición o para comandos no confiables y un entorno de solo lectura o escritura en el espacio de trabajo sin acceso de red habilitado. La política de Codex determina qué acciones requieren confirmación. Solo se ofrece autorizar una ejecución individual cuando el cliente reconoce la solicitud y puede mostrar el comando y la carpeta. Se rechazan los cambios de permisos, los accesos adicionales de red y las solicitudes que el cliente no puede representar con seguridad. La solicitud caduca en 60 segundos. El modo directo se ha probado con un servidor simulado.

Ante un envío incierto en la cola, revisa el historial y la cola en la sesión correspondiente de Codex antes de recuperar el borrador. La revisión consulta la cola sin modificarla. Solo se solicita un retiro tras confirmación explícita y comprobación del destino. El cliente consulta una ventana limitada de turnos y puede carecer de evidencia suficiente para confirmar una entrega. Recuperar el texto no cancela una solicitud ya aceptada por Codex. Volver a enviarlo podría duplicarla.

Si el archivo cifrado resulta ilegible, conserva el original. El motor bloquea la escritura para evitar reemplazarlo o reactivar un borrador anterior. Comprueba los últimos turnos en Codex antes de intentar una recuperación.

## Comunicación de problemas

Para describir un fallo, prepara una reproducción con datos sintéticos e indica la versión de Windows, la de Codex, el modo de ejecución y el resultado observado. Evita publicar datos de cuenta, identificadores reales, rutas privadas, conversaciones, archivos de estado o registros completos. Si el fallo permite acceder a información ajena o enviar mensajes sin autorización, utiliza un canal privado verificado con el responsable del proyecto antes de divulgar detalles técnicos.
