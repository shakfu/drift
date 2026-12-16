//! The command pipeline — the multiplayer-ready entry point for player actions.
//!
//! Every action a player takes is a serializable [`Command`] queued via
//! [`World::queue_command`](crate::World::queue_command) and applied, validated, at
//! a tick boundary (the `command_phase`, which runs first each tick). Modelling
//! actions this way is the structural provision for multiplayer: single-player
//! enqueues locally, a server would enqueue from the network, and in both cases the
//! world applies commands deterministically at the tick. Commands never mutate the
//! world directly, so they can be ordered, replayed, and rejected.
//!
//! See `docs/dev/multiplayer.md` for the surrounding design.

use drift_core::{CommodityId, EquipmentId, Money, Quantity, ShipId, SystemId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::contract::ContractId;
use crate::finance::{FutureSide, LoanId};
use crate::patrol::PatrolId;
use crate::trader::TraderId;

/// Identifies a player. Player 0 is a perfectly good single-player convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlayerId(pub u32);

/// Who controls an agent. NPC agents run the built-in AI; player-owned agents act
/// only on commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Owner {
    #[default]
    Npc,
    Player(PlayerId),
}

/// A player-issued action. Operands are resolved handles (the client/server maps
/// names to ids before issuing), and the whole type is serde-serializable, i.e.
/// already wire-ready. Traders are addressed by a stable [`TraderId`]: a client
/// spawns a ship, reads its server-assigned id from the next world state, and uses
/// that id thereafter — robust across other traders being added or removed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Bring a new player-owned trader into the galaxy. Its id is assigned by the
    /// world and observed in the resulting state.
    Spawn {
        player: PlayerId,
        ship: ShipId,
        at: SystemId,
        capital: Money,
    },
    /// Retire a player trader, removing it from the galaxy.
    Despawn { player: PlayerId, trader: TraderId },
    /// Order a docked player trader to jump to a connected system.
    Jump {
        player: PlayerId,
        trader: TraderId,
        dest: SystemId,
    },
    /// Buy `qty` of a commodity at the trader's current market.
    Buy {
        player: PlayerId,
        trader: TraderId,
        commodity: CommodityId,
        qty: Quantity,
    },
    /// Sell `qty` of a commodity from the hold at the trader's current market.
    Sell {
        player: PlayerId,
        trader: TraderId,
        commodity: CommodityId,
        qty: Quantity,
    },
    /// Claim an open delivery contract for one of the player's traders.
    AcceptContract {
        player: PlayerId,
        trader: TraderId,
        contract: ContractId,
    },
    /// Deliver an accepted contract's cargo at its destination, collecting the
    /// reward. Requires the holding trader to be docked at the destination with
    /// the full quantity in its hold, on or before the deadline.
    FulfillContract {
        player: PlayerId,
        trader: TraderId,
        contract: ContractId,
    },
    /// Borrow `principal` credits against a docked trader, creating a loan that
    /// accrues interest and is due after the run's loan term.
    TakeLoan {
        player: PlayerId,
        trader: TraderId,
        principal: Money,
    },
    /// Repay up to `amount` of a loan from the borrowing trader's capital. Paying
    /// the balance down to zero closes the loan.
    RepayLoan {
        player: PlayerId,
        trader: TraderId,
        loan: LoanId,
        amount: Money,
    },
    /// Insure a docked trader against destruction, paying the premium up front.
    BuyInsurance { player: PlayerId, trader: TraderId },
    /// Open a cash-settled futures position on a commodity at the current spot
    /// price, for a fee. It settles automatically at maturity.
    OpenFuture {
        player: PlayerId,
        trader: TraderId,
        commodity: CommodityId,
        qty: Quantity,
        side: FutureSide,
    },
    /// Report that the player's trader destroyed a pirate in a real-time (flight
    /// layer) fight. The sim removes the pirate, pays the bounty, and credits any
    /// bounty contract — the authoritative bookkeeping for a fight the flight layer
    /// resolved. A stale pirate id is simply rejected.
    DestroyedPirate {
        player: PlayerId,
        trader: TraderId,
        pirate: PatrolId,
    },
    /// Report that the player's trader was destroyed in a real-time fight. The sim
    /// destroys it (cargo lost, respawn scheduled) and pays out any insurance.
    TraderDestroyed { player: PlayerId, trader: TraderId },
    /// Scoop a drifting cargo canister (a kill's spilled loot) into the player's
    /// hold, free of charge. The sim adds as much as the hold can carry; a full
    /// hold rejects it. Reported by the flight layer when the player flies over a
    /// canister.
    ScoopCargo {
        player: PlayerId,
        trader: TraderId,
        commodity: CommodityId,
        qty: Quantity,
    },
    /// Dump `qty` units of a commodity out of the hold into space, as tribute to
    /// pirates or to make room. All of it or nothing: a hold holding less is
    /// rejected, so a client cannot spawn a canister the hold never had.
    /// Reported by the flight layer, which spawns the canister.
    Jettison {
        player: PlayerId,
        trader: TraderId,
        commodity: CommodityId,
        qty: Quantity,
    },
    /// Fit a piece of equipment at the station the trader is docked at.
    ///
    /// The sim owns this rather than the cockpit because it is a money
    /// transaction, and money is the sim's. It checks the four things a shop
    /// checks: that you are docked, that this station's tech level stocks the
    /// item, that you can afford it, and that you are not buying a second one.
    BuyEquipment {
        player: PlayerId,
        trader: TraderId,
        equipment: EquipmentId,
    },
    /// Sell fitted equipment back at the station, for
    /// [`RESALE_NUMERATOR`]/[`RESALE_DENOMINATOR`] of its price.
    SellEquipment {
        player: PlayerId,
        trader: TraderId,
        equipment: EquipmentId,
    },
    /// Pay the station for consumables the cockpit is authoritative for: fuel and
    /// missiles. The sim only moves the money and validates the purchase; the
    /// flight layer adds the fuel to the tank, exactly as it is authoritative for
    /// the fight whose outcome it reports with [`Command::DestroyedPirate`].
    ///
    /// `tenths` is fuel in tenths of a light-year, so a full 7.0 LY tank is 70.
    BuyFuel {
        player: PlayerId,
        trader: TraderId,
        tenths: u32,
    },
    /// Buy `count` missiles for the rack. Requires a missile rack to be fitted.
    BuyMissiles {
        player: PlayerId,
        trader: TraderId,
        count: u32,
    },
    /// A police scan found contraband: confiscate every illegal good in the
    /// hold.
    ///
    /// Reported by the flight layer, which is where the scan happens, in the same
    /// way it reports the outcome of a fight. The sim owns the cargo, so it is
    /// the sim that takes it. Refused if the trader is carrying nothing illegal,
    /// so a client cannot invent a seizure.
    Confiscate { player: PlayerId, trader: TraderId },
}

/// Selling equipment back returns three quarters of its price — enough that
/// swapping a laser is not ruinous, little enough that the ladder is still a
/// ratchet and not a savings account.
pub const RESALE_NUMERATOR: i64 = 3;
pub const RESALE_DENOMINATOR: i64 = 4;

impl Command {
    /// The player that issued the command (for authorization).
    pub fn player(&self) -> PlayerId {
        match *self {
            Command::Spawn { player, .. }
            | Command::Despawn { player, .. }
            | Command::Jump { player, .. }
            | Command::Buy { player, .. }
            | Command::Sell { player, .. }
            | Command::AcceptContract { player, .. }
            | Command::FulfillContract { player, .. }
            | Command::TakeLoan { player, .. }
            | Command::RepayLoan { player, .. }
            | Command::BuyInsurance { player, .. }
            | Command::OpenFuture { player, .. }
            | Command::DestroyedPirate { player, .. }
            | Command::TraderDestroyed { player, .. }
            | Command::ScoopCargo { player, .. }
            | Command::Jettison { player, .. }
            | Command::BuyEquipment { player, .. }
            | Command::SellEquipment { player, .. }
            | Command::BuyFuel { player, .. }
            | Command::BuyMissiles { player, .. }
            | Command::Confiscate { player, .. } => player,
        }
    }
}

/// Why a command was rejected. Rejection is normal (input is untrusted), never
/// fatal: the command is dropped and counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum CommandError {
    #[error("unknown ship id")]
    UnknownShip,
    #[error("unknown or invalid system id")]
    InvalidSystem,
    #[error("no such trader")]
    UnknownTrader,
    #[error("trader is not owned by this player")]
    NotOwner,
    #[error("trader is not docked")]
    NotDocked,
    #[error("destination is not reachable in one jump")]
    Unreachable,
    #[error("this market does not trade that commodity")]
    UnknownGood,
    #[error("not enough capital")]
    InsufficientFunds,
    #[error("not enough stock on the market")]
    InsufficientStock,
    #[error("not enough of that good in the hold")]
    InsufficientCargo,
    #[error("would exceed cargo capacity")]
    OverCapacity,
    #[error("quantity must be positive")]
    ZeroQuantity,
    #[error("no such contract")]
    UnknownContract,
    #[error("contract is not open for acceptance")]
    ContractUnavailable,
    #[error("contract is not held by this trader")]
    ContractNotHeld,
    #[error("contract deadline has passed")]
    ContractExpired,
    #[error("trader is not at the contract's destination")]
    WrongDestination,
    #[error("bounty contract's pirate quota is not yet met")]
    BountyIncomplete,
    #[error("lending is not available in this scenario")]
    LendingUnavailable,
    #[error("loan principal exceeds the maximum")]
    LoanTooLarge,
    #[error("trader already carries the maximum number of loans")]
    TooManyLoans,
    #[error("no such loan")]
    UnknownLoan,
    #[error("loan is not held by this trader")]
    LoanNotHeld,
    #[error("insurance is not available in this scenario")]
    InsuranceUnavailable,
    #[error("trader is already insured")]
    AlreadyInsured,
    #[error("a futures market is not available in this scenario")]
    FuturesUnavailable,
    #[error("futures position exceeds the maximum quantity")]
    FutureTooLarge,
    #[error("trader already carries the maximum number of futures")]
    TooManyFutures,
    #[error("no such pirate")]
    UnknownPatrol,
    /// A real-time kill was reported for a pirate that is not where the reporting
    /// trader is. The flight layer is authoritative only for the fight the player
    /// is actually in, so a report must name a pirate docked in the player's own
    /// system. Harmless to reject single-player; it closes the authority gap the
    /// moment `drift-server` takes this command from a client.
    #[error("that pirate is not in the reporting trader's system")]
    PatrolElsewhere,
    #[error("unknown equipment id")]
    UnknownEquipment,
    /// The station is not industrial enough to stock the item. This is the tech
    /// ladder doing its job: the beam laser is a reason to fly somewhere.
    #[error("this station's tech level does not stock that equipment")]
    TechLevelTooLow,
    #[error("that equipment is already fitted")]
    AlreadyFitted,
    #[error("that equipment is not fitted")]
    NotFitted,
    #[error("no missile rack is fitted")]
    NoMissileRack,
    #[error("the station does not price that service")]
    ServiceUnavailable,
    #[error("that trader is carrying no contraband")]
    NoContraband,
}
