import {defineConfig} from "vite";
import {svelte} from "@sveltejs/vite-plugin-svelte";
export default defineConfig({plugins:[svelte()],resolve:{alias:{"#components":new URL("./jarvisd/ui/src/components",import.meta.url).pathname,"#state":new URL("./jarvisd/ui/src/state",import.meta.url).pathname,"#helpers":new URL("./jarvisd/ui/src/helpers",import.meta.url).pathname}}});
