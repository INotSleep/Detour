// The terminal, its session lines, host key questions, and the login pieces of the host panel.
import type en from "../en/terminal";

const es: typeof en = {
  offerSave: {
    password: (host: string) => `¿Guardar la contraseña de "${host}"?`,
    passphrase: (key: string) => `¿Guardar la frase de contraseña de la clave "${key}"?`,
    saved: "Guardado en la bóveda",
  },
  search: {
    placeholder: "Buscar",
    count: (i: number, n: number) => `${i} de ${n}`,
    none: "Sin resultados",
    prev: "Anterior · Shift+Enter",
    next: "Siguiente · Enter",
    close: "Cerrar · Esc",
  },
  snippets: {
    search: "Nombre o comando",
    insert: "Insertar",
    insertRun: "Insertar y ejecutar",
    others: "Otros fragmentos",
    severalLines: "Aquí, varias líneas se ejecutarían de inmediato",
  },
  menu: {
    find: "Buscar",
    saveOutput: "Guardar la salida en un archivo…",
    record: "Grabar en un archivo…",
    stopRecording: "Detener la grabación",
    splitRight: "Dividir a la derecha",
    splitDown: "Dividir hacia abajo",
    splitRightWith: "Dividir a la derecha con…",
    splitDownWith: "Dividir hacia abajo con…",
    toTab: "Mover a una pestaña nueva",
    sftpRight: "SFTP a la derecha",
    sftpDown: "SFTP abajo",
    closePane: "Cerrar panel",
  },
  /** The output of a session written to a file. */
  record: {
    on: "Grabando en un archivo",
    saved: (file: string) => `Guardado: ${file}`,
    failed: (file: string, error: string) => `Se detuvo la grabación en ${file}: ${error}`,
  },
  hostKey: {
    label: "Clave del host",
    unknown: "Host nuevo",
    changed: "La clave del host ha cambiado",
    fingerprint: "Huella",
    was: "Anterior",
    now: "Actual",
    replace: "Reemplazar clave",
    stop: "Cancelar",
    trust: "Confiar y conectar",
  },
  step: {
    again: "No aceptado, inténtalo de nuevo",
    waiting: "Aprueba el inicio de sesión en tu otro dispositivo",
    checking: "Comprobando…",
    agent: (name: string) => `Se está conectando un agente de IA: ${name}`,
  },
  link: {
    title: "¿Abrir este enlace?",
    open: "Abrir en el navegador",
  },
  session: {
    retry: "Enter: reintentar",
    closed: "Conexión cerrada. Enter: volver a conectar",
    cancelled: "Conexión cancelada",
    cancelledKeyChanged: "Conexión cancelada: la clave del host ha cambiado",
    passphrasePrompt: "Frase de contraseña de la clave: ",
  },
  login: {
    passwordCopied: "Contraseña copiada",
    askOnConnect: "contraseña al conectar",
    saved: "Inicio de sesión personal guardado",
    removed: "Inicio de sesión personal quitado",
    title: "Inicio de sesión personal",
    useShared: "Usar el inicio de sesión compartido",
    useOwn: "Usar mi propio inicio de sesión",
    usingShared: "Desactivado: se usa el inicio de sesión compartido",
    switchedShared: "Se inicia sesión con el compartido",
    switchedOwn: "Se inicia sesión con el tuyo propio",
    setOwn: "Definir inicio de sesión personal",
    user: "Nombre de usuario",
    auth: "Autenticación",
    ownKey: "Mi clave",
    noKeys: "No hay claves personales",
    passwordSaved: "Guardada",
    askPassword: "Preguntar al conectar",
  },
};

export default es;
