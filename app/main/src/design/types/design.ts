export type ResolvedTheme = 'light' | 'dark';
export type ThemePreference = 'light' | 'dark' | 'system';
export type VisibilityMode = 'everyone' | 'hidden';
export type SettingsSection = 'general' | 'themes' | 'trusted-devices';
export type HomeStage = 'idle' | 'single-file' | 'queue' | 'sending' | 'success';

export type FileCategory = 'image' | 'pdf' | 'archive' | 'video' | 'audio' | 'document' | 'code' | 'other';

export interface ReceivedFile {
  id: string;
  name: string;
  sender: string;
  size: string;
  category: FileCategory;
  previewUrl?: string;
  justFinished?: boolean;
}

export interface IncomingTransfer {
  id: string;
  sender: string;
  fileName: string;
  state: 'WaitingForUserConsent' | 'ReceivingFiles' | 'Cancelled' | 'Rejected' | 'Disconnected' | string;
  progress: number;
  indeterminate?: boolean;
  isTrusted?: boolean;
}

export interface QueuedFile {
  id: string;
  name: string;
  extension: 'PDF' | 'MOV' | 'ZIP' | string;
  description: string;
  size: string;
  sizeMb: number;
  previewUrl?: string;
}

export interface DiscoveredDevice {
  id: string;
  name: string;
  subtitle: string;
  type: 'phone' | 'laptop';
}

export interface TrustedDevice {
  id: string;
  name: string;
  subtitle: string;
  type: 'phone' | 'laptop';
}

export interface UriRule {
  scheme: string;
  description: string;
  app: string;
  options: string[];
  removable?: boolean;
}

export interface ReceiveNotification {
  title: string;
  fileName: string;
  sender: string;
  category: FileCategory;
}

export interface GeneralSettings {
  directCopyLimitMb: number;
  saveFolder: string;
  askWhereToSave: boolean;
  saveEvenWhenCopying: boolean;
  autoCopyReceivedText: boolean;
  autoCleanCompletedAfter10Min: boolean;
}

export const DEFAULT_RECEIVED_FILES: ReceivedFile[] = [
  {
    id: 'recv-1',
    name: 'Foto vacanze.jpg',
    sender: 'Pixel di Alex',
    size: '2,4 MB',
    category: 'image',
  },
  {
    id: 'recv-2',
    name: 'Preventivo.pdf',
    sender: 'Laptop di casa',
    size: '820 KB',
    category: 'pdf',
  },
  {
    id: 'recv-3',
    name: 'Archivio.zip',
    sender: 'Laptop di casa',
    size: '6,1 MB',
    category: 'archive',
  },
];

export const DEFAULT_SINGLE_FILE: QueuedFile = {
  id: 'q-1',
  name: 'Presentazione.pdf',
  extension: 'PDF',
  description: 'Documento PDF',
  size: '4,8 MB',
  sizeMb: 4.8,
};

export const DEFAULT_QUEUED_FILES: QueuedFile[] = [
  DEFAULT_SINGLE_FILE,
  {
    id: 'q-2',
    name: 'Demo.mov',
    extension: 'MOV',
    description: 'Video QuickTime',
    size: '18,6 MB',
    sizeMb: 18.6,
  },
  {
    id: 'q-3',
    name: 'Materiali.zip',
    extension: 'ZIP',
    description: 'Archivio ZIP',
    size: '4,2 MB',
    sizeMb: 4.2,
  },
];

export const DEFAULT_DISCOVERED_DEVICES: DiscoveredDevice[] = [
  {
    id: 'dev-pixel',
    name: 'Pixel di Alex',
    subtitle: 'Android · disponibile',
    type: 'phone',
  },
  {
    id: 'dev-laptop',
    name: 'Laptop di casa',
    subtitle: 'Dispositivo personale',
    type: 'laptop',
  },
];

export const DEFAULT_TRUSTED_DEVICES: TrustedDevice[] = [
  {
    id: 'trusted-laptop',
    name: 'Laptop di casa',
    subtitle: 'Dispositivo personale',
    type: 'laptop',
  },
];

export const DEFAULT_URI_RULES: UriRule[] = [
  {
    scheme: 'https:',
    description: 'Web sicuro',
    app: 'App di sistema',
    options: ['App di sistema', 'Safari', 'Firefox'],
  },
  {
    scheme: 'http:',
    description: 'Web',
    app: 'App di sistema',
    options: ['App di sistema', 'Safari', 'Firefox'],
  },
  {
    scheme: 'mailto:',
    description: 'Posta elettronica',
    app: 'Mail',
    options: ['App di sistema', 'Mail', 'Outlook'],
  },
  {
    scheme: 'ftp:',
    description: 'Trasferimento file',
    app: 'App di sistema',
    options: ['App di sistema', 'Cyberduck', 'FileZilla'],
  },
];

export const ADDABLE_URI_SCHEMES: Array<Omit<UriRule, 'app' | 'options'>> = [
  { scheme: 'tel:', description: 'Chiamate telefoniche', removable: true },
  { scheme: 'sms:', description: 'Messaggi SMS', removable: true },
  { scheme: 'webcal:', description: 'Calendari sottoscritti', removable: true },
];

export const DEFAULT_GENERAL_SETTINGS: GeneralSettings = {
  directCopyLimitMb: 10,
  saveFolder: 'Download',
  askWhereToSave: false,
  saveEvenWhenCopying: false,
  autoCopyReceivedText: true,
  autoCleanCompletedAfter10Min: false,
};

export const DEFAULT_RECEIVE_NOTIFICATION: ReceiveNotification = {
  title: 'File ricevuto',
  fileName: 'Foto vacanze.jpg',
  sender: 'Pixel di Alex',
  category: 'image',
};
