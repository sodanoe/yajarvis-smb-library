import {mount} from "svelte";
import LibraryHarness from "./LibraryHarness.svelte";
import "./jarvisd/ui/src/app.css";
import "./jarvisd/ui/src/interface.css";
import "./jarvisd/ui/src/preferences.css";
mount(LibraryHarness,{target:document.getElementById("qa-library"),props:{tab:new URLSearchParams(location.search).get("tab")||"albums"}});
