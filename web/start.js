// 載入 WebAssembly（內容由 tools/build-web 產生）。CSP 不允許寫在網頁裡的程式，所以是單獨的檔案。
import init from "./app.js";
init({ module_or_path: "app.wasm" }).catch((error) => {
  console.error(error);
  const text = document.getElementById("loading");
  if (text) text.textContent = "無法載入網頁，請更新瀏覽器，或重新整理再試一次";
});
