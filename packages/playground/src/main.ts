import { createApp } from "vue";
import EditorWorker from "monaco-editor-core/esm/vs/editor/common/services/editorWebWorkerMain.js?worker";
import App from "./App.vue";
import "./style.css";
import { registerVueLanguage } from "./editor/vueLanguage";
import { registerLanguages } from "./editor/languageConfigs";

globalThis.MonacoEnvironment = { getWorker: () => new EditorWorker() };

// Register languages for Monaco
registerVueLanguage();
registerLanguages();

const app = createApp(App);
app.mount("#app");
