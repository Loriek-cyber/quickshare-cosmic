import type { ResolvedTheme } from '../types/design';

const figmaSvgs = import.meta.glob<string>('./figma/*.svg', {
  eager: true,
  query: '?url',
  import: 'default',
});

const asset = (file: string): string => {
  const key = `./figma/${file}`;
  return figmaSvgs[key] ?? new URL(key, import.meta.url).href;
};

export interface ThemeAssets {
  windowClose: string;
  windowMinimize: string;
  windowMaximize: string;
  settings: string;
  fileImage: string;
  filePdf: string;
  fileArchive: string;
  radarRingOuter: string;
  radarRingMid: string;
  radarRingInner: string;
  radarDotTop: string;
  radarDotBottom: string;
  radarUpload: string;
  radarCompactRingOuter: string;
  radarCompactRingMid: string;
  radarCompactRingInner: string;
  radarCompactDotTop: string;
  radarCompactDotBottom: string;
  radarCompactUpload: string;
  badgePdf: string;
  badgeMov: string;
  badgeZip: string;
  plus: string;
  plusAction: string;
  minus: string;
  devicePhone: string;
  deviceLaptop: string;
  chevronRight: string;
  chevronDown: string;
  navGeneral: string;
  navGeneralActive: string;
  navThemes: string;
  navThemesActive: string;
  navTrusted: string;
  navTrustedActive: string;
  toggleOff: string;
  toggleOn: string;
  themePreviewLight: string;
  themePreviewDark: string;
  themePreviewSystem: string;
  themeIconLight: string;
  themeIconDark: string;
  themeIconSystem: string;
  radioSelectedCircle: string;
  radioSelectedCheck: string;
  radioUnselected: string;
  transferSending: string;
  transferSuccess: string;
}

export const FIGMA_ASSETS: Record<ResolvedTheme, ThemeAssets> = {
  light: {
    windowClose: asset('139619f734e2c75e.svg'),
    windowMinimize: asset('9b2c608d738a7276.svg'),
    windowMaximize: asset('50527d585aac4151.svg'),
    settings: asset('4803bfc73c8e71a8.svg'),
    fileImage: asset('89e46530bb56a90a.svg'),
    filePdf: asset('44bff12d1314076d.svg'),
    fileArchive: asset('c711b50d5c768d8b.svg'),
    radarRingOuter: asset('28ef45f3ca1d43ec.svg'),
    radarRingMid: asset('e1b0e6277a10da08.svg'),
    radarRingInner: asset('114d1855f02ad894.svg'),
    radarDotTop: asset('86fac4981199c731.svg'),
    radarDotBottom: asset('865efeb65b9bfe9e.svg'),
    radarUpload: asset('8ec48f4c6dc1c9a6.svg'),
    radarCompactRingOuter: asset('9be3b27066e15f10.svg'),
    radarCompactRingMid: asset('24b61e1b8b1fe2a7.svg'),
    radarCompactRingInner: asset('072c65abcb0ef3b9.svg'),
    radarCompactDotTop: asset('46242f946a4d4fd9.svg'),
    radarCompactDotBottom: asset('4e11c64d75558f25.svg'),
    radarCompactUpload: asset('64263ff337abd975.svg'),
    badgePdf: asset('3f8ce705fae16f51.svg'),
    badgeMov: asset('98b86349adad4a49.svg'),
    badgeZip: asset('20ae2df09a557a54.svg'),
    plus: asset('ddbde43c008b7220.svg'),
    plusAction: asset('384767089befd7db.svg'),
    minus: asset('dfa4f6c86cec33e8.svg'),
    devicePhone: asset('c44a3860320278d7.svg'),
    deviceLaptop: asset('6155b9dfdc2f9519.svg'),
    chevronRight: asset('8da374884cfd12a4.svg'),
    chevronDown: asset('28cc20beb17e5c37.svg'),
    navGeneral: asset('fcff9b406eb780b8.svg'),
    navGeneralActive: asset('69b8b9a3e547e3d3.svg'),
    navThemes: asset('de632739e1d4842d.svg'),
    navThemesActive: asset('957725b9c488bbcc.svg'),
    navTrusted: asset('e6654073ee355a1c.svg'),
    navTrustedActive: asset('b3c1ce10330b0bc1.svg'),
    toggleOff: asset('ccc2ac71e0e8753f.svg'),
    toggleOn: asset('a625007ddc0999ce.svg'),
    themePreviewLight: asset('92d4e4a474cb03c7.svg'),
    themePreviewDark: asset('f876165e0b9f069f.svg'),
    themePreviewSystem: asset('386969dc7e40c0f3.svg'),
    themeIconLight: asset('aa4431c938607df1.svg'),
    themeIconDark: asset('9d1b47152e3cd30a.svg'),
    themeIconSystem: asset('d590914b0226a69c.svg'),
    radioSelectedCircle: asset('d3b07cc962faaf75.svg'),
    radioSelectedCheck: asset('af747797524f3748.svg'),
    radioUnselected: asset('0929b2d6683fd35f.svg'),
    transferSending: asset('04089b21cc4ef740.svg'),
    transferSuccess: asset('7064c9e7a9389a65.svg'),
  },
  dark: {
    windowClose: asset('c76cacc77a4b079e.svg'),
    windowMinimize: asset('8d7e39cf3b26181d.svg'),
    windowMaximize: asset('ff8ae8a6aac99436.svg'),
    settings: asset('044538c6cbf23500.svg'),
    fileImage: asset('a768488be05afd02.svg'),
    filePdf: asset('ecc60910ef8171d6.svg'),
    fileArchive: asset('ba59fc652bcc01c8.svg'),
    radarRingOuter: asset('b816c60a3ecae8e4.svg'),
    radarRingMid: asset('c88b0a8490f379af.svg'),
    radarRingInner: asset('e954cee178831110.svg'),
    radarDotTop: asset('1f83d5b7cb3c6f7e.svg'),
    radarDotBottom: asset('309524073491e7e3.svg'),
    radarUpload: asset('0124c25b3edafd37.svg'),
    radarCompactRingOuter: asset('5cace594958a5ad0.svg'),
    radarCompactRingMid: asset('502ec29567f927e9.svg'),
    radarCompactRingInner: asset('7f5270b9d00eddd8.svg'),
    radarCompactDotTop: asset('fe49395fc842dcec.svg'),
    radarCompactDotBottom: asset('50fc7c4e4c88e99a.svg'),
    radarCompactUpload: asset('296bf30271ea4e7c.svg'),
    badgePdf: asset('8316408ed7543993.svg'),
    badgeMov: asset('7c8d14d20b458c90.svg'),
    badgeZip: asset('0f6b8df68c4aad0e.svg'),
    plus: asset('893424b84ec2a7a3.svg'),
    plusAction: asset('fa31b86a229405bd.svg'),
    minus: asset('a80515cfed9d292c.svg'),
    devicePhone: asset('26de070317b815f4.svg'),
    deviceLaptop: asset('74cd0ed35cfb67c8.svg'),
    chevronRight: asset('3fc2f8972a4d8d12.svg'),
    chevronDown: asset('a0d4208ee88d5f62.svg'),
    navGeneral: asset('8eb66c82d5b7202b.svg'),
    navGeneralActive: asset('85a486f9d5a73912.svg'),
    navThemes: asset('74fb1dd92ba194db.svg'),
    navThemesActive: asset('a49367e65f587c71.svg'),
    navTrusted: asset('595de2f5fc01e686.svg'),
    navTrustedActive: asset('50a5343e619a4302.svg'),
    toggleOff: asset('e1bd602e4cba0aaa.svg'),
    toggleOn: asset('3cfc64cdf6985e63.svg'),
    themePreviewLight: asset('92d4e4a474cb03c7.svg'),
    themePreviewDark: asset('f876165e0b9f069f.svg'),
    themePreviewSystem: asset('386969dc7e40c0f3.svg'),
    themeIconLight: asset('2417c834932ab944.svg'),
    themeIconDark: asset('2bd469e4531033d3.svg'),
    themeIconSystem: asset('eb4531ef5b08ec35.svg'),
    radioSelectedCircle: asset('20b75ac18abc0ff3.svg'),
    radioSelectedCheck: asset('0736ff6f5c31fb98.svg'),
    radioUnselected: asset('498fb06e8e500707.svg'),
    transferSending: asset('a435125464a27a23.svg'),
    transferSuccess: asset('d3b2952d1a8b8d25.svg'),
  },
};

export function getThemeAssets(theme: ResolvedTheme): ThemeAssets {
  return FIGMA_ASSETS[theme];
}
