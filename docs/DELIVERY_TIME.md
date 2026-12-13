# Water delivery time of dry and pre-action systems

> **Unverified – use at your own risk.** The water delivery time has not been
> verified. Unlike the Hazen–Williams calculation, which was tested against a
> baseline of results from established calculation programs, it has **no
> baseline**: it has not been checked against any approved or listed simulator
> or against real-world trip tests. The checks below only show that the model
> reproduces textbook solutions and one published research program; they are not
> a verification. Do not rely on the result; confirm the delivery time with a
> listed program or a trip test.

How the plugin calculates the water delivery time (`SPRI_DELIVERY`), what it is
based on, how it was checked and where its limits are. The user steps are in the
user guide, section 4 (*Water delivery time*).

Code: `crates/spri-calc/src/delivery/` (simulation), `crates/spri-ocs/src/features/delivery.rs`
(command), `crates/spri-ocs/src/features/dry.rs` (report, limits),
`crates/spri-ocs/src/features/dry_valves.rs` (valve and accelerator data).

## What is calculated

The open sprinklers open at time 0. The result is

- the **trip time**: when the dry pipe valve opens;
- **first water** at every open sprinkler;
- the **water delivery time**: first water at the last open sprinkler;
- the transit time (delivery time − trip time).

The end point is first water. NFPA 13-2025 8.2.4.3 and FM count until the design
pressure at the most remote sprinkler is reached and maintained; that pressure
build-up is not included. No safety factor is applied: the designer judges the
margin. NFPA 13 8.2.4.3 accepts calculated times from a listed program only; this
program is not listed, and the report says so.

## Open sprinklers

NFPA 13-2025 8.2.4.3 times the delivery "from the selected most-remote
sprinkler(s)"; Table 8.2.4.3.2 gives their number and the time limit:

| Hazard | Open sprinklers | Limit |
|---|---|---|
| Dwelling unit | 1 | 15 s |
| Light | 1 | 60 s |
| Ordinary 1 and 2 | 2 | 50 s |
| Extra 1 and 2 | 4 | 45 s |
| High-piled storage | 4 | 40 s |

FM DS 2-0 uses 1, 2 or 4 sprinklers in the same way; VdS CEA 4001 10.2 one test
device (fill time 60 s or 90 s by design density).

The designer picks the open sprinklers. With none picked, the plugin takes the
standard's number by the arrangement of NFPA 13 8.2.4.4: the most remote sprinkler
by pipe length from the valve, the next one on its branch line, and for four the
two on the branch line whose tee is nearest along the main. A picked number that
differs from the table is calculated and reported with a warning.

## Model

**Trip phase.** The air downstream of the dry valve vents through the open
sprinklers. Each sprinkler is an orifice whose effective area follows from its
K-factor alone (`K = A_eff·√(2/ρ)`; the K-factor already contains the real
discharge coefficient). The mass flow is choked or subsonic compressible orifice
flow. The air is isothermal at 20 °C by default. The valve trips when the air
gauge pressure falls to the trip pressure,

    trip pressure = static water pressure at the valve / trip ratio,

or when the accelerator acts, whichever is first.

**Accelerator.** Either a pressure drop plus a mechanical delay (Reliable Model B1,
Bulletin 323: 3.5 psi drop + 1 s) or a fixed trip time from the manufacturer or a
trip test.

**Transit phase.** Rigid (incompressible) water columns fill the pipe tree from the
supply. Every wet pipe obeys

    ρ·l/A · dQ/dt = H_up − H_down + ρ·g·(z_up − z_down) − Δp_friction(Q)

with `H` the total pressure, continuous at junctions. A pipe being filled has its
water front at the air pressure plus the front's velocity head. Friction uses the
calculation's friction law (Hazen–Williams or Darcy–Weisbach) over the wetted
length, fittings pro rata. The supply pressure follows the supply data at the
flowing rate.

**Air regions.** As the water passes tees the dry space splits into regions. A
region with a dry open sprinkler vents; a region without one is a trapped pocket
that the water compresses (polytropic, isothermal by default) but never fills.

**Numerics.** The pressures on the tree are solved exactly leaf to root; time is
integrated with an adaptive Dormand–Prince 5(4) method with exact location of the
trip, the accelerator and every front arrival.

## Valve data

| Valve | Trip ratio | Minimum air pressure | Source |
|---|---|---|---|
| Generic | 5.5 : 1 | trip pressure + 20 psi | NFPA 13 rule for valves without instructions |
| Tyco DPV-1 | 5.5 : 1 | Table B, by supply pressure | Tyco TFP1020 |
| Viking G-6000 / G-4000 | 5.75 : 1 | Table 2, minimum setting | Viking F_022111 |
| Reliable DDX-LP | 0.811 · static (bar) + 4 | Table F, "not less than" | Reliable Bulletin 338 (03/2024) |

The air pressure table row is the first one whose supply pressure is not below the
static pressure at the valve (no interpolation; the data sheets give none). Above
the last row its value is used and the report warns. The designer can enter the
air pressure instead.

The Victaulic Series 768 is not listed: its trip point is not published. The Tyco
ACC-1 accelerator gives no trip-time method in its data sheet; use a fixed trip
time from Tyco or a test.

## Checks

These are consistency checks, not a verification (see the notice at the top):
none of them is an approved or listed simulator or a measured trip test of a real
system. The test suite (`crates/spri-calc/src/delivery/tests.rs`,
`crates/spri-calc/tests/delivery_kangastie.rs`, `crates/spri-ocs/tests/dry_delivery.rs`)
compares the simulation with:

- the closed-form isothermal choked blowdown `p = p0·exp(−t/τ)`;
- the analytic filling of a frictionless pipe against ambient air;
- Kangastie (2017), Table 6.1: valve trip times for 750 l and 4000 l systems
  (isothermal, within 4 %);
- Reliable Bulletin 323 Table B: accelerator operating times;
- Kangastie (2017), section 7.1 and Appendix A: a 4.8 m³ system with 108
  sprinklers and a supply curve (below).

Reference: H. Kangastie, *Calculation of Water Delivery Time in Dry Pipe Sprinkler
Systems*, M.Sc. thesis, Tampere University of Technology, 2017 (open access,
https://trepo.tuni.fi/handle/123456789/24838).

### Kangastie's 4.8 m³ system

Dry volume and trip time agree with the thesis. For the transit, Kangastie's own
program fills a 2.25 m³ dead-end main before the open sprinkler, as if it lay on
the flow path. Routed that way, the plugin gives 21.41 s and 22.52 s against his
21.4 s and 22.5 s, with the same peak air pressure. On the network as drawn, the
air in that dead-end main is trapped and takes little water, and the plugin gives
12.8 s. The commercial program Kangastie compared with gave 22.2 s on the drawn
network; the reason is not known.

## Limits

- Air in dead-end mains is treated as trapped. For systems with a large dead-end
  main the time may be optimistic compared with other programs (see above).
- Pumps, foam premix (power-law fluid) and looped or gridded dry systems are not
  calculated; NFPA 13 and VdS do not allow looped dry systems.
- One dry valve and one water supply per network.
- The pressure build-up after first water is not calculated.
- Unverified: no baseline, no comparison with an approved or listed simulator,
  no comparison with measured trip tests of real systems.
