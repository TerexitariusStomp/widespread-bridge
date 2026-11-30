// SPDX-License-Identifier: AGPL-3.0-or-later
pragma solidity ^0.8.20;

interface IERC20 {
    function transferFrom(address from, address to, uint256 value) external returns (bool);
    function transfer(address to, uint256 value) external returns (bool);
    function balanceOf(address account) external view returns (uint256);
}

/// @title Widespread USDC bounty escrow — Arc settlement rail
/// @notice One escrow per market. The verifier is the dg-ship attestation
///         oracle: it releases funds only after work is verified. Disputes
///         freeze escrow and resolve through the arbitrator (Kleros rail in
///         production; verifier-arbiter on testnet).
contract WidespreadEscrow {
    IERC20 public immutable usdc;
    address public verifier;

    // 1 live · 2 paid · 3 disputed · 4 refunded
    struct Bounty {
        address funder;
        address worker;
        uint256 amount;   // USDC, 6 decimals
        uint64 deadline;
        uint8 state;
    }

    mapping(bytes32 => Bounty) public bounties;

    event BountyCreated(bytes32 indexed id, address indexed funder, address indexed worker, uint256 amount, uint64 deadline);
    event BountyPaid(bytes32 indexed id, address indexed to, uint256 amount);
    event BountyDisputed(bytes32 indexed id);
    event BountyRefunded(bytes32 indexed id, address indexed funder, uint256 amount);
    event VerifierChanged(address indexed verifier);

    error Exists();
    error NotLive();
    error NotVerifier();
    error NotParty();
    error NotDisputed();
    error NotRefundable();
    error TransferFailed();

    constructor(IERC20 _usdc, address _verifier) {
        usdc = _usdc;
        verifier = _verifier;
    }

    function create(bytes32 id, address worker, uint256 amount, uint64 deadline) external {
        if (bounties[id].funder != address(0)) revert Exists();
        if (!usdc.transferFrom(msg.sender, address(this), amount)) revert TransferFailed();
        bounties[id] = Bounty(msg.sender, worker, amount, deadline, 1);
        emit BountyCreated(id, msg.sender, worker, amount, deadline);
    }

    /// @notice Verifier releases escrow to the worker on a verified dg-ship attestation.
    function payout(bytes32 id) external {
        if (msg.sender != verifier) revert NotVerifier();
        Bounty storage b = bounties[id];
        if (b.state != 1) revert NotLive();
        b.state = 2;
        if (!usdc.transfer(b.worker, b.amount)) revert TransferFailed();
        emit BountyPaid(id, b.worker, b.amount);
    }

    /// @notice Either party can freeze escrow into dispute (appeals lane).
    function dispute(bytes32 id) external {
        Bounty storage b = bounties[id];
        if (b.state != 1) revert NotLive();
        if (msg.sender != b.funder && msg.sender != b.worker) revert NotParty();
        b.state = 3;
        emit BountyDisputed(id);
    }

    /// @notice Arbitrator resolves a dispute. On testnet the verifier acts as
    ///         arbiter; production routes through WidespreadArbitrable/Kleros.
    function resolveDispute(bytes32 id, bool payWorker) external {
        if (msg.sender != verifier) revert NotVerifier();
        Bounty storage b = bounties[id];
        if (b.state != 3) revert NotDisputed();
        b.state = 2;
        address to = payWorker ? b.worker : b.funder;
        if (!usdc.transfer(to, b.amount)) revert TransferFailed();
        emit BountyPaid(id, to, b.amount);
    }

    /// @notice Funder reclaims escrow after deadline if no work was verified.
    function refund(bytes32 id) external {
        Bounty storage b = bounties[id];
        if (b.state != 1 || block.timestamp <= b.deadline || msg.sender != b.funder) revert NotRefundable();
        b.state = 4;
        if (!usdc.transfer(b.funder, b.amount)) revert TransferFailed();
        emit BountyRefunded(id, b.funder, b.amount);
    }

    function setVerifier(address v) external {
        if (msg.sender != verifier) revert NotVerifier();
        verifier = v;
        emit VerifierChanged(v);
    }
}
