// Entry point embedded only by the Fedora verifier. Vite shares the terminal
// client module with the real application entry in that build.
export { invoke } from '@tauri-apps/api/core';
export { terminalApi } from '../src/terminal-api';
