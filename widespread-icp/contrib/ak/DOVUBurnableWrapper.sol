// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import "@openzeppelin/contracts/access/Ownable.sol";

/// @title DOVUBurnableWrapper — RegNet-ready wrapper for DOVU
/// @notice Same shape as B3TRBurnableWrapper: 1:1 lock-mint, redeemable
///         principal, irreversible burnForRegen path with a readable
///         BurnedForRegen event = the regnet-eval evidence leg.
contract DOVUBurnableWrapper is ERC20, Ownable {
    using SafeERC20 for IERC20;

    IERC20 public immutable dovu;
    address public regenSink;

    event BurnedForRegen(address indexed burner, uint256 amount, string note);
    event RegenSinkSet(address indexed sink);

    constructor(address dovu_)
        ERC20("Wrapped DOVU RegNet", "wDOVU")
        Ownable(msg.sender)
    {
        require(dovu_ != address(0), "dovu=0");
        dovu = IERC20(dovu_);
    }

    function setRegenSink(address sink) external onlyOwner {
        require(regenSink == address(0), "sink set");
        require(sink != address(0), "sink=0");
        regenSink = sink;
        emit RegenSinkSet(sink);
    }

    function wrap(uint256 amount) external {
        dovu.safeTransferFrom(msg.sender, address(this), amount);
        _mint(msg.sender, amount);
    }

    function unwrap(uint256 amount) external {
        _burn(msg.sender, amount);
        dovu.safeTransfer(msg.sender, amount);
    }

    function burnForRegen(uint256 amount, string calldata note) external {
        require(regenSink != address(0), "no sink");
        _burn(msg.sender, amount);
        dovu.safeTransfer(regenSink, amount);
        emit BurnedForRegen(msg.sender, amount, note);
    }
}
