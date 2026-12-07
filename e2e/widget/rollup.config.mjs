import typescript from '@rollup/plugin-typescript';
import resolve from '@rollup/plugin-node-resolve';
import commonjs from '@rollup/plugin-commonjs';
import terser from '@rollup/plugin-terser';

// The widget (public/widget.html) and the end-to-end benchmark page (public/bench-e2e.html).
// ES modules, so the prover and the PIR client load lazily through dynamic import().
export default {
  input: { 'widget.min': 'src/widget.ts', 'bench-e2e.min': 'src/bench-e2e.ts' },
  output: {
    dir: 'dist',
    format: 'es',
    entryFileNames: '[name].js',
    chunkFileNames: '[name]-[hash].js',
    sourcemap: true,
  },
  plugins: [
    resolve({ browser: true }),
    commonjs(),
    typescript({ tsconfig: './tsconfig.json', declaration: false, outDir: 'dist' }),
    terser(),
  ],
};
