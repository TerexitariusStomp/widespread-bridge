// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

interface IXERC20 {
    function mint(address _user, uint256 _amount) external;
    function burn(address _user, uint256 _amount) external;
}

/// @title CanisterBridgeAdapter — per-chain bridge adapter for AKK's
///        canister-native burn-and-mint bridge.
/// @notice Deployed once per chain, whitelisted in the chain's xERC20
///         as a "bridge" with per-direction rate limits (ERC-7281 token
///         buckets — the in-contract backstop). The ICP market canister's
///         chain-key ECDSA address is the only privileged caller for
///         bridgeIn; anyone can bridgeOut (it burns THEIR balance).
///
/// Security model: the adapter is dumb by design — it does NOT verify
/// source-chain proofs. Verification is the canister's job (>=2 RPC
/// sources + finality depth + challenge window + watchtower disputes).
/// The contract-side rate bucket bounds losses even if the canister
/// path is ever the failure (loss <= maxLimit + rate*detection-time).
///
/// Deploy: `forge create CanisterBridgeAdapter --constructor-args
///         <xERC20> <CANISTER_EOA>` — same address on every chain via
///         the CREATE2 factory at 0x4e59b44847b379578588920cA78FbF26c0B4956C.
contract CanisterBridgeAdapter {
    IXERC20 public immutable token;
    /// @notice the ICP market canister's chain-key ECDSA address — the
    ///         sole caller of bridgeIn. NOT a multisig, NOT an MPC set:
    ///         the address belongs to a replicated state machine.
    address public immutable canister;

    /// @notice emitted on the source chain — the canister's bridgeOut
    ///         verification reads this log from the tx receipt.
    /// @param outId keccak(chainid, user, destChainId, dest, amount, nonce)
    /// @param user the burner (unindexed — user already in outId preimage)
    /// @param amount burned on this chain
    /// @param destChainId EVM chain id of the destination
    /// @param destRecipient address to mint to on the destination
    event BridgeOut(
        bytes32 indexed outId,
        address indexed user,
        uint256 amount,
        uint64 destChainId,
        address destRecipient
    );

    /// @notice emitted on the destination — pairs the mint to the
    ///         source burn's outId (the canister's audit trail).
    event BridgeIn(bytes32 indexed outRef, address indexed to, uint256 amount);

    /// @dev per-user nonce so identical burns produce distinct outIds.
    mapping(address => uint256) public nonces;

    error NotCanister();
    error ZeroAmount();

    constructor(IXERC20 _token, address _canister) {
        token = _token;
        canister = _canister;
    }

    /// @notice Burn `amount` of the caller's AKK and emit the event the
    ///         canister watches. Rate-limited by this adapter's xERC20
    ///         burn bucket.
    function bridgeOut(uint64 destChainId, address destRecipient, uint256 amount)
        external returns (bytes32 outId) {
        if (amount == 0) revert ZeroAmount();
        outId = keccak256(abi.encode(
            block.chainid, msg.sender, destChainId, destRecipient,
            amount, nonces[msg.sender]++));
        token.burn(msg.sender, amount);
        emit BridgeOut(outId, msg.sender, amount, destChainId, destRecipient);
    }

    /// @notice Mint `amount` on this chain, paired to a confirmed source
    ///         burn. Only the canister's chain-key EOA may call — the
    ///         canister calls it after the source burn clears
    ///         >=2-source confirmation + finality depth + the challenge
    ///         window. Rate-limited by this adapter's mint bucket.
    function bridgeIn(address to, uint256 amount, bytes32 outRef) external {
        if (msg.sender != canister) revert NotCanister();
        token.mint(to, amount);
        emit BridgeIn(outRef, to, amount);
    }
}
