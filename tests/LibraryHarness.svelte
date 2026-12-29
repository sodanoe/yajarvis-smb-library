<script>
import PluginLibrary from "./jarvisd/ui/src/routes/player/components/PluginLibrary/PluginLibrary.svelte";
let {tab}=$props();
let selected=$state.raw(null);
// The actual Player.svelte parent sets externalPlaylist with a changed key
// when a collection is selected; keep that same flow in this local harness.
</script>
<PluginLibrary source="smb-library" name="Локальная медиатека SMB" embed={true} externalTab={tab} externalPlaylist={selected || undefined} onselectplaylist={(playlist)=>{selected={key:playlist.ID,playlist}}}/>
