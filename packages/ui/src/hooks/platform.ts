/** 界面跑在 Mac 上（WKWebView）。只用来选文字和「主机还是连过去」；某项功能有没有，看宿主给不给，不看这里。 */
export function isMac(): boolean {
  return typeof navigator !== "undefined" && /Macintosh/u.test(navigator.userAgent);
}
