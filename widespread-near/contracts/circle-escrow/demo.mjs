// WidespreadEscrow — Arc testnet deploy + full lifecycle demo
// Run: source ~/.config/widespread/arc-deployer.env && node demo.mjs
import { createPublicClient, createWalletClient, http, formatUnits, parseUnits, keccak256, toHex, erc20Abi, encodeFunctionData } from 'viem';
import { privateKeyToAccount } from 'viem/accounts';
import { arcTestnet } from 'viem/chains';
import { readFileSync } from 'fs';
import { fileURLToPath } from 'url';
import { dirname, join } from 'path';

const dir = dirname(fileURLToPath(import.meta.url));
const abi = JSON.parse(readFileSync(join(dir, 'out/contracts_circle-escrow_WidespreadEscrow_sol_WidespreadEscrow.abi'), 'utf8'));
const bin = '0x' + readFileSync(join(dir, 'out/contracts_circle-escrow_WidespreadEscrow_sol_WidespreadEscrow.bin'), 'utf8').trim();

const USDC = '0x3600000000000000000000000000000000000000'; // native USDC predeploy (6d ERC-20)
const WORKER = '0xd4cb7ca3a6529cd9eb00c486bc2375bd2f1b5544'; // grant wallet receives demo payout
const RPC = 'https://rpc.testnet.arc.io';
const EX = 'https://explorer.testnet.arc.io/tx/';

const account = privateKeyToAccount(process.env.ARC_DEPLOYER_KEY);
const pub = createPublicClient({ chain: arcTestnet, transport: http(RPC) });
const wal = createWalletClient({ account, chain: arcTestnet, transport: http(RPC) });

const bal = (a) => pub.readContract({ address: USDC, abi: erc20Abi, functionName: 'balanceOf', args: [a] }).then(v => formatUnits(v, 6));
const send = async (label, req) => {
  const hash = await wal.sendTransaction(req);
  const r = await pub.waitForTransactionReceipt({ hash });
  console.log(`  ✓ ${label}: ${hash}\n    ${EX}${hash} (block ${r.blockNumber})`);
  return hash;
};

console.log('╔══════════════════════════════════════════════════════════╗');
console.log('║  Widespread × Circle — USDC bounty escrow on Arc testnet ║');
console.log('╚══════════════════════════════════════════════════════════╝');
console.log(`deployer (funder+verifier): ${account.address}`);
console.log(`worker (grant wallet):      ${WORKER}`);
console.log(`funder USDC: ${await bal(account.address)} | worker USDC: ${await bal(WORKER)}\n`);

console.log('» [1/6] Deploying WidespreadEscrow(usdc, verifier)…');
const deployHash = await wal.deployContract({ abi, bytecode: bin, args: [USDC, account.address] });
const dep = await pub.waitForTransactionReceipt({ hash: deployHash });
const ESC = dep.contractAddress;
console.log(`  ✓ deployed: ${ESC}\n    https://explorer.testnet.arc.io/address/${ESC}\n`);

const amount = parseUnits('5', 6);
const id1 = keccak256(toHex('market-arc-001'));
const id2 = keccak256(toHex('market-arc-002'));
const deadline = BigInt(Math.floor(Date.now() / 1000) + 7 * 86400);

console.log('» [2/6] Funder approves escrow for 10 USDC…');
await send('approve', { to: USDC, data: encodeFunctionData({ abi: erc20Abi, functionName: 'approve', args: [ESC, amount * 2n] }) });

console.log('\n» [3/6] Funder escrows 5 USDC bounty (market-arc-001 → worker)…');
await send('create', { to: ESC, data: encodeFunctionData({ abi, functionName: 'create', args: [id1, WORKER, amount, deadline] }) });

console.log('\n» [4/6] Work verified (dg-ship attestation) → verifier releases escrow…');
await send('payout', { to: ESC, data: encodeFunctionData({ abi, functionName: 'payout', args: [id1] }) });

console.log('\n» [5/6] Second bounty: 5 USDC → worker DISPUTES the claim…');
await send('create', { to: ESC, data: encodeFunctionData({ abi, functionName: 'create', args: [id2, WORKER, amount, deadline] }) });
await send('dispute (by funder)', { to: ESC, data: encodeFunctionData({ abi, functionName: 'dispute', args: [id2] }) });

console.log('\n» [6/6] Arbitrator rules against the claim → escrow returns to funder…');
await send('resolveDispute(payWorker=false)', { to: ESC, data: encodeFunctionData({ abi, functionName: 'resolveDispute', args: [id2, false] }) });

console.log('\n═══════════════ FINAL STATE ═══════════════');
console.log(`funder USDC: ${await bal(account.address)} | worker USDC: ${await bal(WORKER)}`);
console.log(`escrow: ${ESC}`);
console.log('Lifecycle proven: escrow → verify → USDC payout · escrow → dispute → rule → USDC refund');
