// The terminal, its session lines, host key questions, and the login pieces of the host panel.
import type en from "../en/terminal";

const uk: typeof en = {
  offerSave: {
    password: (host: string) => `Зберегти пароль для «${host}»?`,
    passphrase: (key: string) => `Зберегти пароль ключа «${key}»?`,
    saved: "Збережено у сховищі",
  },
  search: {
    placeholder: "Знайти",
    count: (i: number, n: number) => `${i} з ${n}`,
    none: "Немає",
    prev: "Попереднє · Shift+Enter",
    next: "Наступне · Enter",
    close: "Закрити · Esc",
  },
  snippets: {
    search: "Назва або команда",
    insert: "Вставити",
    insertRun: "Вставити й запустити",
    others: "Інші сніпети",
    severalLines: "Кілька рядків тут одразу виконаються",
  },
  menu: {
    find: "Знайти",
    saveOutput: "Зберегти вивід у файл…",
    record: "Записувати у файл…",
    stopRecording: "Зупинити запис",
    splitRight: "Розділити праворуч",
    splitDown: "Розділити донизу",
    splitRightWith: "Розділити праворуч з…",
    splitDownWith: "Розділити донизу з…",
    toTab: "Винести в нову вкладку",
    sftpRight: "SFTP праворуч",
    sftpDown: "SFTP знизу",
    closePane: "Закрити панель",
  },
  /** The output of a session written to a file. */
  record: {
    on: "Триває запис у файл",
    saved: (file: string) => `Збережено: ${file}`,
    failed: (file: string, error: string) => `Запис у ${file} зупинено: ${error}`,
  },
  hostKey: {
    label: "Ключ хоста",
    unknown: "Новий хост",
    changed: "Ключ хоста змінився",
    fingerprint: "Відбиток",
    was: "Був",
    now: "Зараз",
    replace: "Замінити ключ",
    stop: "Скасувати",
    trust: "Довіряти й підключитися",
  },
  step: {
    again: "Не прийнято, спробуйте ще раз",
    waiting: "Підтвердьте вхід на іншому пристрої",
    checking: "Перевірка…",
    agent: (name: string) => `Підключається ШІ-агент: ${name}`,
  },
  link: {
    title: "Відкрити це посилання?",
    open: "Відкрити в браузері",
  },
  session: {
    retry: "Enter: повторити",
    closed: "З'єднання закрито. Enter: перепідключитися",
    cancelled: "Підключення скасовано",
    cancelledKeyChanged: "Підключення скасовано: ключ хоста змінився",
    passphrasePrompt: "Пароль ключа: ",
  },
  login: {
    passwordCopied: "Пароль скопійовано",
    askOnConnect: "пароль під час підключення",
    saved: "Свій вхід збережено",
    removed: "Свій вхід прибрано",
    title: "Свій вхід",
    useShared: "Входити спільним",
    useOwn: "Входити зі своїми даними",
    usingShared: "Вимкнено: вхід спільний",
    switchedShared: "Вхід спільний",
    switchedOwn: "Вхід зі своїми даними",
    setOwn: "Указати свій вхід",
    user: "Користувач",
    auth: "Вхід",
    ownKey: "Свій ключ",
    noKeys: "Немає особистих ключів",
    passwordSaved: "Збережено",
    askPassword: "Питати під час підключення",
  },
};

export default uk;
