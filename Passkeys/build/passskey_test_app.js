// src/passkey_test_app.ts
import express from 'express';
const app = express();
const port = 3000;
app.get('/', (req, res) => {
    res.send('Hello World');
});
app.listen(port, () => {
    console.log(`Connected successfully on port ${port}`);
});
//# sourceMappingURL=passskey_test_app.js.map