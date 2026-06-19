// @ts-check

import express from 'express';
import type {Express} from 'express';
import path from 'path';

import {
     verifyRegistrationResponse,
     verifyAuthenticationResponse
} from '@simplewebauthn/server';

import type {
    VerifiedRegistrationResponse,
    VerifiedAuthenticationResponse,
    WebAuthnCredential
} from '@simplewebauthn/server';

import {
     urlencoded,
     json
} from 'body-parser';

import cors from 'cors';

const app: Express = express();

require('dotenv').config();

interface StoredUser {
  credentialID: string;
  credentialPublicKey: Uint8Array<ArrayBuffer>;
  counter: number;
  credentialDeviceType?: string;
  credentialBackedUp?: boolean;
  transports?: string[];
}

const base64url = require('base64url');
app.use(cors({ origin: '*' }));
app.use(urlencoded({ extended: false }));
app.use(json());
let users: {[key: string]: StoredUser} = {};
let challenges: {[key: string]: string} = {};
const rpId = 'localhost';
const expectedOrigin = ['http://localhost:3000'];

//Starts server
app.listen(process.env.PORT || 3000, err => {
    if (err) throw err;
    console.log('Server started on port', process.env.PORT || 3000);
});

// TODO: what's the magic filepath here?
app.use(express.static(path.join(__dirname, 'passkey-frontend/dist/passkey-frontend/browser'))); 

// Method for creating new credentials
app.post('/register/start', (req, res) => {
    let username: string = req.body.username;
    let challenge: string = getNewChallenge();

    challenges[username] = convertChallenge(challenge);

    const pubKey: PublicKeyCredentialCreationOptionsJSON = {
        challenge: challenge,
        rp: {id: rpId, name: 'webauthn-app'},
        user: {id: username, name: username, displayName: username},
        pubKeyCredParams: [ 
            {type: 'public-key', alg: -7}, // ES256
            {type: 'public-key', alg: -257}, // RS256
        ],
        authenticatorSelection: {
            authenticatorAttachment: 'platform',
            userVerification: 'required',
            residentKey: 'preferred',
            requireResidentKey: false,
        }
    };
    res.json(pubKey);
});

// Stores created credential information
app.post('/register/finish', async (req, res) => {
    const username = req.body.username;
    // Verify the attestation response
    let verification: VerifiedRegistrationResponse;
    try {
        verification = await verifyRegistrationResponse({
            response: req.body.data,
            expectedChallenge: challenges[username]!, // I assert this to be non-null for now; TODO: fix
            expectedOrigin:expectedOrigin
        });
    } catch (error: unknown) {
        console.error(error);

        return res.status(400).send({
            error: error instanceof Error ? error.message : 'Unknown error',
        });
    }

    const {verified, registrationInfo} = verification;
    // const cred: WebAuthnCredential;
    if (verified && registrationInfo) {
        users[username] = {
        credentialID: registrationInfo.credential.id,
        credentialPublicKey: registrationInfo.credential.publicKey,
        counter: registrationInfo.credential.counter,
        credentialDeviceType: registrationInfo.credentialDeviceType,
        credentialBackedUp: registrationInfo.credentialBackedUp,
        transports: req.body.data.response.transports,
      };
        return res.status(200).send(true);
    }
    res.status(500).send(false);
});

// Authentication start
app.post('/login/start', (req, res) => {
    let username = req.body.username;
    if (!users[username]) {
        return res.status(404).send(false);
    }
    let challenge = getNewChallenge();
    challenges[username] = convertChallenge(challenge);

    const pubKey: PublicKeyCredentialRequestOptionsJSON = {
        challenge,
        rpId,
        allowCredentials: [{
            type: 'public-key',
            id: users[username].credentialID,
            transports: ['internal'],
        }],
        userVerification: 'preferred',
    }
    res.json(pubKey);
});

// Authentication Verification
app.post('/login/finish', async (req, res) => {
    let username = req.body.username;
    if (!users[username]) {
       return res.status(404).send(false);
    }
    let verification: VerifiedAuthenticationResponse;
    try {
        const user: StoredUser = users[username];
        verification = await verifyAuthenticationResponse({
            expectedChallenge: challenges[username]!,
            response: req.body.data,
            authenticator: {
                credentialID: user.credentialID,
                credentialPublicKey: user.credentialPublicKey,
                counter: user.counter,
                transports: user.transports,
            },
            expectedRPID: rpId,
            expectedOrigin,
            requireUserVerification: false
        });
    } catch (error: unknown) {
        console.error(error);

        return res.status(400).send({
            error: error instanceof Error ? error.message : 'Unknown error',
        });
    }
    const {verified} = verification;
    return res.status(200).send({
        res: verified
    });
});

function getNewChallenge() {
    return Math.random().toString(36).substring(2);
}
function convertChallenge(challenge: string) {
    return btoa(challenge).replaceAll('=', '');
}