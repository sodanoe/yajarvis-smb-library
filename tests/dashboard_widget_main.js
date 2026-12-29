import {mount} from "svelte";
import HomePlayer from "./jarvisd/ui/src/routes/components/HomePlayer/HomePlayer.svelte";
import {musicData} from "./jarvisd/ui/src/state/player.js";
import {reload} from "./jarvisd/ui/src/state/panelState.js";
import "./jarvisd/ui/src/app.css";
import "./jarvisd/ui/src/interface.css";
import "./jarvisd/ui/src/preferences.css";
void reload().then(()=>{mount(HomePlayer,{target:document.getElementById("qa-widget")});window.refreshMusic=musicData;});
