import { initSync, check_updates } from "./pkg/geoip_refresh_worker.js";
import module from "./pkg/geoip_refresh_worker_bg.wasm";

initSync({ module });

export default {
  async scheduled(_event, env) {
    console.log(await check_updates(env));
  },
};
