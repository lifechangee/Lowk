<script lang="ts">
  import Button from '../lib/components/Button.svelte';
  import Modal from '../lib/components/Modal.svelte';
  import { api } from './api';
  import { errText } from './errors';
  import { tm } from './i18n';
  import { library, ui } from './state.svelte';

  const close = () => { ui.localOnlyAsk = null; };
  async function turnOn() {
    const folder = ui.localOnlyAsk!;
    close();
    try { await api.folderUpdate(folder, { allow_cloud: false }); await library.reload(); } catch (e) { ui.notify(errText(e)); }
  }
</script>

<Modal open={ui.localOnlyAsk !== null} title={tm('m.localOnlyAsk.title')} width={420} closeLabel={tm('common.close')} onclose={close}>
  <p>{tm('m.localOnlyAsk.body')}</p>
  {#snippet footer()}
    <Button onclick={close}>{tm('common.cancel')}</Button>
    <Button variant="primary" onclick={turnOn}>{tm('m.localOnlyAsk.on')}</Button>
  {/snippet}
</Modal>

<style>
  p { margin: 0; color: var(--tx2); }
</style>
