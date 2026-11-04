"use strict";
const installButton = document.querySelector("#install");
const help = document.querySelector("#install-help");
let installPrompt = null;
window.addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  installPrompt = event;
  installButton.textContent = "アプリをインストール ＋";
});
function installed() {
  installPrompt = null;
  installButton.textContent = "追加済み ✓";
  installButton.disabled = true;
}
if (window.matchMedia("(display-mode: standalone)").matches || navigator.standalone) installed();
window.addEventListener("appinstalled", installed);
installButton.addEventListener("click", async () => {
  if (!installPrompt) { help.showModal(); return; }
  const prompt = installPrompt;
  installPrompt = null;
  try {
    await prompt.prompt();
    await prompt.userChoice;
  } catch { help.showModal(); }
  if (!installButton.disabled) installButton.textContent = "アプリとして追加 ＋";
});
document.querySelector("#close-help").addEventListener("click", () => help.close());
document.querySelector("#copy").addEventListener("click", async () => {
  const input = document.querySelector("#endpoint");
  const status = document.querySelector("#copy-status");
  try {
    await navigator.clipboard.writeText(input.value);
    status.textContent = "接続先URLをコピーしました。";
  } catch {
    input.focus(); input.select();
    status.textContent = "URLを選択しました。お使いの端末のコピー操作をご利用ください。";
  }
});
if ("serviceWorker" in navigator) {
  window.addEventListener("load", () => {
    navigator.serviceWorker.register("/sw.js", { scope: "/", updateViaCache: "none" })
      .catch(() => { /* The online page remains usable if offline support is unavailable. */ });
  });
}
