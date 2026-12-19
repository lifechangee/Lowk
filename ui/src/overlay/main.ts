import { mount } from 'svelte';
import App from './App.svelte';

if (location.hash === '#probe') {
  document.documentElement.style.background = document.body.style.background = '#ff00ff';
} else {
  mount(App, { target: document.getElementById('app')! });
}
