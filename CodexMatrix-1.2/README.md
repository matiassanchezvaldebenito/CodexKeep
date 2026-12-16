# Codex Matrix 1.2 para Windows

Esta versión sirve como referencia funcional. Al volver de una pausa, los cuadros comparten el intento de conexión. Si falla, Matrix vuelve a localizar Codex y repite el inicio una sola vez. La recuperación de lectura no vuelve a enviar turnos. Un fallo persistente deja el historial en pantalla y espacia las consultas posteriores hasta 30 segundos.

**Abrir diagnóstico local** desde la bandeja registra una muestra de la interfaz y del servidor por separado. Las entradas de historial incluyen la posición del cuadro en el momento del evento, numerada desde 1. El valor 0 representa una operación global o un cuadro ya retirado. No se guardan rutas, identificadores de chat ni contenido de las conversaciones en ese registro.

Las medidas de memoria se expresan en MiB. `wsMiB` incluye las páginas residentes compartibles, `privateWsMiB` cuenta las residentes privadas cuando Windows lo permite y `commitMiB` representa la memoria privada comprometida. Un servidor inactivo aparece como `idle`.

Abre **Codex Matrix** desde Inicio. Requiere .NET Desktop Runtime 8 x64, Git para mostrar ramas y una sesión iniciada en Codex para Windows.

## Retomar el trabajo

1. Pulsa **Añadir chat**. Busca el título, el proyecto o la ruta de la carpeta. Elige una conversación o crea una nueva en una carpeta. Puedes tener hasta seis.
2. Escribe y pulsa **Enter**. Usa **Mayús + Enter** para otra línea. Puedes pegar imágenes y arrastrar archivos. Los archivos distintos de imágenes se referencian por ruta local.
3. Matrix usa Codex con terminal de forma predeterminada. Si necesita abrir el chat en Codex, Windows puede llevar esa ventana al frente. El primer mensaje de un chat nuevo también usa esta vía. Para permitir conversación directa sin garantía de terminal, desmarca **⋯ → Usar Codex con terminal**.
4. Mientras trabaja, redacta otra instrucción y pulsa **Encolar**. Se enviará al completar el turno. **En cola · Recuperar** la devuelve al editor. Si la aplicación se cierra antes, revisa el borrador recuperado.
5. En **⋯ → Añadir nota privada**, escribe qué queda por hacer. La nota se guarda en Matrix, fuera del mensaje enviado al modelo. Las flechas amplían el cuadro. Arrastra la cabecera para ordenar y haz doble clic en el título para renombrarlo localmente.
6. La rama se lee del checkout de Git. Si trabajas en varios repositorios pulsa la línea de la rama para asociarlos. Dos conversaciones en la misma carpeta comparten la rama activa. Una advertencia señala la coincidencia.
7. La **×** del cuadro lo retira de Matrix y conserva la conversación en Codex. **Deshacer** permite recuperar hasta 20 retirados recientes, incluso tras salir.

## Si un turno se detiene

Las aprobaciones y la detención de un turno controlado por Codex se resuelven en Codex. Si no hay actividad, pulsa **Ver en Codex** y comprueba la aprobación o la cola. Un turno interrumpido puede dejar la cola en pausa. Reanúdala en Codex. Si Matrix indica un envío incierto, pulsa **Revisar envío**. Si aún está en cola, Matrix ofrece retirarlo antes de recuperar el borrador. Si ya llegó, evita reenviarlo.

## Windows y mantenimiento

El icono junto al reloj permite activar el inicio con Windows, elegir un atajo y abrir el diagnóstico local. Los avisos de respuesta son genéricos y dependen de la configuración de Windows. Cerrar durante un envío mantiene Matrix en la bandeja hasta terminar.

Para actualizar, cierra Matrix desde la bandeja y ejecuta el instalador generado localmente. Las notas, selección y borradores se guardan cifrados para tu usuario bajo `%LOCALAPPDATA%\CodexMatrix\Data`. Se conservan al desinstalar.

## Compilación y comprobaciones

Compila con `dotnet build Checks/MatrixVerification.csproj -c Release`. En una carpeta de prueba ejecuta el binario de comprobación sin parámetros para validar la reconexión simulada, recuperación de borradores, conciliación del historial y privacidad del diagnóstico. Usa `--history` para medir seis conversaciones sintéticas de hasta 24 turnos y comprobar el desplazamiento. Estas dos modalidades funcionan sin iniciar Codex. La modalidad con archivo de identificadores consulta conversaciones reales. El reloj del ensayo descuenta las suspensiones y la hibernación.

Desde el directorio de la aplicación en PowerShell usa `dotnet build CodexMatrix.csproj -c Release`. Para validar la recuperación local ejecuta `dotnet run --project Checks/MatrixVerification.csproj -c Release` desde un directorio temporal con la ruta completa del proyecto. Opcionalmente pasa un archivo JSON con seis identificadores de ensayo y las horas de observación. El observador lee los chats sin enviar mensajes y guarda una captura y resultados en su directorio de ejecución. Crea un archivo vacío llamado `stop` allí para terminar la observación en la siguiente muestra.

Para reconstruir el instalador publica con `dotnet publish CodexMatrix.csproj -c Release -o ../.tmp/matrix12-publish` y ejecuta `./packaging/Build-Setup.ps1 -PublishDir ../.tmp/matrix12-publish -OutputDir ./dist`.
