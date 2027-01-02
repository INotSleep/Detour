// The terminal, its session lines, host key questions, and the login pieces of the host panel.
const en = {
  offerSave: {
    password: (host: string) => `Save password for "${host}"?`,
    passphrase: (key: string) => `Save passphrase for key "${key}"?`,
    saved: "Saved to vault",
  },
  search: {
    placeholder: "Find",
    count: (i: number, n: number) => `${i} of ${n}`,
    none: "No results",
    prev: "Previous · Shift+Enter",
    next: "Next · Enter",
    close: "Close · Esc",
  },
  /** The list of snippets over a terminal. */
  snippets: {
    search: "Name or command",
    insert: "Insert",
    insertRun: "Insert and run",
    others: "Other snippets",
    severalLines: "Several lines would run at once here",
  },
  menu: {
    find: "Find",
    saveOutput: "Save output to file…",
    record: "Record to file…",
    stopRecording: "Stop recording",
    splitRight: "Split right",
    splitDown: "Split down",
    splitRightWith: "Split right with…",
    splitDownWith: "Split down with…",
    toTab: "Move to new tab",
    sftpRight: "SFTP on the right",
    sftpDown: "SFTP below",
    closePane: "Close pane",
  },
  /** The output of a session written to a file. */
  record: {
    on: "Recording to a file",
    saved: (file: string) => `Saved: ${file}`,
    failed: (file: string, error: string) => `Recording to ${file} stopped: ${error}`,
  },
  hostKey: {
    label: "Host key",
    unknown: "New host",
    changed: "Host key changed",
    fingerprint: "Fingerprint",
    was: "Previous",
    now: "Current",
    replace: "Replace key",
    /** Backing out of a changed key: the safe choice. */
    stop: "Cancel",
    trust: "Trust and connect",
  },
  /** A step of a login after the first one: a code, an approval on a phone. */
  step: {
    again: "Not accepted, try again",
    waiting: "Approve the login on your other device",
    checking: "Checking…",
    touch: "Touch your security key",
    agentWaits: "ssh-agent is waiting for your approval",
    agent: (name: string) => `An AI agent is connecting: ${name}`,
  },
  /** A link the server wrote, clicked in the terminal. */
  link: {
    title: "Open this link?",
    open: "Open in browser",
  },
  /** Lines the app writes into the terminal. */
  session: {
    retry: "Enter: retry",
    closed: "Connection closed. Enter: reconnect",
    cancelled: "Connection cancelled",
    cancelledKeyChanged: "Connection cancelled: host key changed",
    passphrasePrompt: "Key passphrase: ",
  },
  login: {
    passwordCopied: "Password copied",
    askOnConnect: "password on connect",
    saved: "Personal login saved",
    removed: "Personal login removed",
    title: "Personal login",
    useShared: "Use shared login",
    useOwn: "Use my own login",
    usingShared: "Off: the shared login is used",
    switchedShared: "Logging in with the shared login",
    switchedOwn: "Logging in with your own login",
    setOwn: "Set personal login",
    user: "Username",
    auth: "Authentication",
    ownKey: "My key",
    noKeys: "No personal keys",
    passwordSaved: "Saved",
    askPassword: "Ask when connecting",
  },
};

export default en;
