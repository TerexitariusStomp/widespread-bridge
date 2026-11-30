// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import "@openzeppelin/contracts/access/Ownable.sol";

/// @title B3TRBurnableWrapper — RegNet-ready wrapper for B3TR
/// @notice Anti Krisis requires burnable RegNets with a chainfusion-readable
///         burn event. B3TR has no native burn path; this wrapper locks B3TR
///         1:1 and issues wB3TR with an irreversible burn + a readable
///         BurnedForRegen event (the evidence leg regnet-eval reads).
///         Deploy + verify with Foundry; the deploy tx is itself the
///         deploy-verify pack's evidence.
contract B3TRBurnableWrapper is ERC20, Ownable {
    using SafeERC20 for IERC20;

    IERC20 public immutable b3tr;
    /// @notice set after deploy via regnet-eval admission (deploy-verify leg)
    address public regenSink;

    event BurnedForRegen(address indexed burner, uint256 amount, string note);
    event RegenSinkSet(address indexed sink);

    constructor(address b3tr_)
        ERC20("Wrapped B3TR RegNet", "wB3TR")
        Ownable(msg.sender)
    {
        require(b3tr_ != address(0), "b3tr=0");
        b3tr = IERC20(b3tr_);
    }

    function setRegenSink(address sink) external onlyOwner {
        require(regenSink == address(0), "sink set");
        require(sink != address(0), "sink=0");
        regenSink = sink;
        emit RegenSinkSet(sink);
    }

    /// @notice lock B3TR, mint wB3TR 1:1
    function wrap(uint256 amount) external {
        b3tr.safeTransferFrom(msg.sender, address(this), amount);
        _mint(msg.sender, amount);
    }

    /// @notice redeem B3TR 1:1 — principal always exits (unruggable)
    function unwrap(uint256 amount) external {
        _burn(msg.sender, amount);
        b3tr.safeTransfer(msg.sender, amount);
    }

    /// @notice the RegNet path: burns wB3TR AND the backing B3TR by
    ///         sending underlying to the immutable regen sink.
    ///         Burn-to-mine is the PoB evidence leg.
    function burnForRegen(uint256 amount, string calldata note) external {
        require(regenSink != address(0), "no sink");
        _burn(msg.sender, amount);
        b3tr.safeTransfer(regenSink, amount);
        emit BurnedForRegen(msg.sender, amount, note);
    }
}
