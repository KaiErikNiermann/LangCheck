import { mount } from 'svelte'
import './words.css'
import Words from './Words.svelte'

const app = mount(Words, {
  target: document.getElementById('app')!,
})

export default app
