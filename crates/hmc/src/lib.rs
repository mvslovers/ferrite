//! What `ferritectl` takes from the HMC of D128: the CPCs it knows and
//! how their SEs are reached, [`inventory`] (`cpcs.toml`). The HMC's
//! window and the model behind it were removed (D250); the commit before
//! that removal is where they are found again.

pub mod inventory;
