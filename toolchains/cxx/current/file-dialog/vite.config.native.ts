import { mergeConfig } from 'vite';
import browser from '../vite.config';

export default mergeConfig(browser, {
    build: { rollupOptions: { input: { chooser: 'chooser.html' } } },
});
