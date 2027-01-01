# Sources

Ferrite is a clean-room implementation: behaviour is implemented from the
manuals listed here, and code comments cite them. This file records
**which edition** of each manual is the normative reference for the project.

Scans of most of them are at bitsavers (`http://bitsavers.org/pdf/ibm/`,
mirrored at `bitsavers.informatik.uni-stuttgart.de`). They are not stored in
this repository. Cite them by form number, edition, section title and
printed page number (for example `GA22-7000-10, "Exceptions Associated with
the PSW", p. 6-9`), not by PDF page index.

## Architecture

| Form number | Title | Edition used |
|---|---|---|
| GA22-7000 | IBM System/370 Principles of Operation | -10 (Sep 1987) |
| SA22-7085 | IBM System/370 Extended Architecture Principles of Operation | -1 (Jan 1987) |
| SA22-7200 | IBM Enterprise Systems Architecture/370 Principles of Operation | -0 (Aug 1988) |
| SA22-7093 | IBM System/370 High Accuracy Arithmetic | -0 (Jan 1984) |
| SA22-7094 | IBM System/370 Mathematical Assists | -1 (Dec 1984) |
| SA22-7095 | IBM 370-XA Interpretive Execution | -0 (Jan 1984) |
| A22-6821 | IBM System/360 Principles of Operation | -7 (Dec 1967) |

Earlier editions, for historical comparison (not normative):

| Form number | Edition | Note |
|---|---|---|
| GA22-7000-0 | First edition (Jun 1970) | 32 pages; describes only the differences from System/360 and must be read together with the System/360 Principles of Operation, A22-6821 |
| GA22-7000-4 | Fifth edition (Sep 1975) | |
| GA22-7000-6 | Seventh edition (Mar 1980) | |
| GA22-7000-7 | Eighth edition (Mar 1981) | |
| SA22-7085-0 | First edition (Mar 1983) | first edition that describes INSERT PROGRAM MASK and DIVIDE (extended) |

GA22-7000-10 states that it obsoletes and replaces GA22-7000-8, GA22-7000-9
and Technical Newsletters GN22-0644 and GN22-0683; those are not needed.

## Extensions beyond the base S/370 architecture

Sources for the assists and for what the control programs expect of them.

| Form number | Title | Edition used |
|---|---|---|
| GA22-7072 | IBM System/370 Extended Facility | -0 (Jan 1978) |
| GA22-7079 | IBM System/370 Assists for MVS | -1 (Oct 1981) |
| GA22-7074 | IBM System/370 Virtual-Machine Assist and Shadow-Table-Bypass Assist | -0 (May 1980) |
| SY20-0886 | IBM Virtual Machine Facility/370 System Logic and Problem Determination Guide, Volume 1 (CP), Release 6 | -1 (Mar 1979) |
| LY20-0892 | VM/SP Release 5 System Logic and Problem Determination Guide, Volume 1 (CP) | -4 (Dec 1986) |
| GA24-3947 | IBM 4381 Processor Model Groups 1 and 2 Functional Characteristics (no ECPS in its text) | -1 (Mar 1984) |
| SC19-6203 | VM/SP System Programmer's Guide (IUCV, chapter 15: "an operation exception in the real hardware", p. 149; DIAGNOSE X'008', pp. 279-284) | -3 (Release 4, Dec 1984) |
| GC20-1807 | IBM Virtual Machine Facility/370 System Programmer's Guide, Release 6 (DIAGNOSE, pp. 182-186, 198-199; the 3203's buffers, p. 223) | -7 |
| — | Hercules Emulator V4.00 User Reference Guide (DIAG8CMD 5.27, SHCMDOPT 5.69, SH 8.158, the command groups of Appendix D; published documentation, in the TK5 release) | V4.00 (draft of 2015-11-21) |
| SC24-5288 | VM/SP System Facilities for Programmers (IUCV, chapter 2: the opcode B2F0, p. 124) | -0 (Release 5, Dec 1986) |
| SC24-5435 | VM/ESA CP Programming Services for 370 (chapter 3, IUCV) | -01 |

### Optional instructions beyond S/370

| Form number | Title | Edition used |
|---|---|---|
| SA22-7201 | IBM Enterprise Systems Architecture/390 Principles of Operation | -06 (Seventh Edition, Jul 1999) and -08 (Ninth Edition, Jun 2003) |
| SA22-7208 | Enterprise Systems Architecture/390 Data Compression (COMPRESSION CALL and its dictionaries) | -01 (Second Edition, Nov 1996) |
| SA22-7209 | IBM Enterprise Systems Architecture/390 Reference Summary (its preface lists, by facility, the instructions that a model may lack) | -02 (Third Edition, Nov 1999) |
| SA22-7832 | z/Architecture Principles of Operation | -12 (Sep 2019); -13 (May 2022; MOVE RIGHT TO LEFT, pp. 7-304, 7-305, facility bit 61, p. 4-102) |

### Cross-references (not normative)

Lists that help to find the IBM manual for an instruction. Nothing is
implemented from them: they cite no manual, and only the IBM manual of the
facility counts.

| Reference | What it gives |
|---|---|
| Jan Jaeger, "Instructions not listed in Principles of Operation or your yellow/pink/blue/white reference card", <https://www.cbttape.org/~jjaeger/opcodes.html> (no date) | Op codes and names of instructions outside the Principles of Operation: the MVS assists (370 and XA), the CP assists (370), the SIE assist and later facilities. No sources, no description of the operation. |

## Machines and I/O configuration

| Form number | Title | Edition used |
|---|---|---|
| GC28-1027 | MVS/XA Input/Output Configuration Program User's Guide and Reference | -7 (Sep 1989); -5 (Oct 1985) for the 3203 (p. D-6) |
| GC24-3964 | 4381 Processor IOCP User's Guide and Reference | -3 (Feb 1986) |
| GA22-7060 | IBM 3033 Processor Complex Functional Characteristics | -3 (Jan 1979) |
| GA22-7011 | IBM System/370 Model 158 Functional Characteristics (power-on, stopped state, the Load function; the alter/display frame and store status) | -4 (Apr 1976) |
| GC38-0607 | S/390 Multiprise 3000 Support Element Operations Guide (profiles, load during activation in basic mode; Display or Alter, Store Status) | -01 (Feb 2001) |
| GC38-0097 | ES/9000 and ES/3090 IOCP User's Guide and ESCON CTC Reference | -05 |
| SA22-7120 | IBM 3090 Processor Complex Channel Characteristics and Configuration Guide | -5 |
| SA22-7121 | IBM 3090 Processor Complex Functional Characteristics | -6 |
| GA24-3763 | IBM 4341 Processor Model Group 2 Functional Characteristics (model profiles) | -1 |
| GA22-7088 | IBM 3084 Functional Characteristics (model profiles) | -4 |
| GC20-2021 | A Guide to the IBM 4381 Processor (its features beside the 4341's) | -2 (Apr 1986) |
| GC28-1025 | MVS/System Product Version 1 General Information Manual (which processors have the 3033 extension) | -12 (Mar 1985) |
| GG22-9387 | Introduction to the IBM 3084 Processor Complex | -00 |

## Channels

| Form number | Title | Edition used |
|---|---|---|
| GA22-6974 | System/360 and System/370 I/O Interface Channel to Control Unit OEM Information | -9 (Feb 1988); also -10 (Sep 1992) |
| GA22-6983 | Channel-to-Channel Adapter (special feature description) | -0 (Mar 1972) |
| GA22-6845 | System/360 and System/370 Direct Control and External Interrupt Features OEM Information | -3 (Jul 1971) |

## Telecommunication

| Form number | Title | Edition used |
|---|---|---|
| GA27-2703 | IBM 2703 Transmission Control Component Description | -2 (Sep 1970) |
| A27-3012 | IBM 2702/2703 Transmission Controls OEM Information (where GA27-2703 is silent) | -0 (Feb 1968) |
| GA24-3415 | IBM 2741 Communications Terminal | -3 |
| A27-3002 | IBM 2740/2741 OEM Information | -0 |
| GA27-3004 | General Information - Binary Synchronous Communications (BSC's control characters and procedures) | -2 (Oct 1970) |
| A27-3004 | General Information - Binary Synchronous Communications, the first edition (the CRC polynomials, p. 11) | -0 |
| GA27-3005 | IBM 2780 Data Transmission Terminal Component Description | -3 (1971) |
| GA27-3145 | IBM 3776/3777 Component Description (ch. 6, 3780 compatibility, in place of the 3780's GA27-3063; the 3203 model 3, p. 5-1) | -2 (1981) |
| GC23-0002 | OS/VS2 MVS SPL: JES2 (VS2 3.7; RMTnnn, LINEnnn, /*SIGNON) | -0 (1976) |
| README.COMMADPT | Hercules' published "Preliminary 2703 BSC Support" (the TCP convention of a BSC line; its documentation only, no code) | SDL Hyperion |
| GC28-0645 | OS/VS2 TSO Terminal User's Guide, Release 3.8 (App. C, the Teletype Models 33 and 35; the 2741, pp. 147-155) | -4 (Jun 1978, TNL GN28-4753) |
| GC30-2024 | OS/MFT and OS/MVT TCAM Programmer's Guide, Release 21 (TWX, IDs, TSO's Inhibit; the 2741, its translate tables, App. D Fig. 42) | -3 (Jul 1972) |
| GY30-2029 | OS/MFT and OS/MVT TCAM Logic, Release 21 (App. D, TCAM's channel programs) | -3 (Jul 1972) |
| GC27-6980 | OS/VS BTAM (the TWX section; the 2741, pp. 96-99) | -4 (Mar 1982) |
| SC23-0070 | Network Job Entry: Formats and Protocols | -03 (Apr 1998) |
| SA22-7539 | Network Job Entry: Formats and Protocols, with chapter 12, "TCP/IP Transmission" | -02 (Apr 2007) |

## Control units and devices

| Form number | Title | Edition used |
|---|---|---|
| GA26-3599 | IBM 2314 / 2844 Component Description | -6 (Nov 1971) |
| GA26-1592 | Reference Manual for IBM 3830 Storage Control Model 1 and IBM 3330 Disk Storage | -5 (Nov 1976) |
| GA26-1615 | Reference Manual for IBM 3330 Series Disk Storage | -3 (Aug 1974) |
| GA26-1617 | IBM 3830 Storage Control Model 2 | -3 (Mar 1974) |
| GA26-1638 | Introduction to IBM 3350 Direct Access Storage | -0 (Jul 1975) |
| GX20-1983 | IBM 3350 Reference Summary | -0 (Jan 1977) |
| GA26-1664 | IBM 3380 Direct Access Storage Description and User's Guide | -3 (Dec 1984) |
| GA26-1661 | IBM 3880 Storage Control Description | -9 (Sep 1987) |
| GA32-0098 | IBM 3990 Storage Control Introduction | -1 (Jul 1990) |
| GA32-0099 | IBM 3990 Storage Control Reference (Models 1, 2 and 3; Appendix A, the Read Device Characteristics bytes of the 3380 and the 3390; cited by topic number) | -06 (Dec 1994, BookManager) |
| GA32-0274 | IBM 3990 Storage Control Reference for Model 6 | -05 |
| SC26-7298 | IBM Enterprise Storage Server (ESS) System/390 Command Reference (Appendix A, the 3390's device characteristics as the ESS has them) | -01 (Jun 2000) |
| GC26-7006 | IBM RAMAC Array DASD | -01 |
| GC26-4574 | Using the IBM 3390 Direct Access Storage in an MVS Environment | -03 |
| GA26-1619 | Reference Manual for IBM 3340/3344 Disk Storage | -4 (Jul 1975) |
| GX20-1979 | IBM 3344 Direct Access Storage Reference Summary (the 70F's and the B2F's fixed heads, the 3344's logical volumes) | -0 |
| GA26-1666 | IBM 3375 Direct Access Storage Description and User's Guide | -2 (Apr 1983) |
| GA26-1657 | IBM 3370 Direct Access Storage Description | -1 |
| ST68-0606 | OS/VS2 System Data Areas (VS2 Release 1; DSCB entries, a poor scan) | -0 (1972) |
| GC28-0708, GC28-0710 | OS/VS2 Debugging Handbook, volumes 1 and 3 (Release 3.7) | -1, -0 |
| GA32-0020 | IBM 3803/3420 Magnetic Tape Subsystems Component Description | -0 (Nov 1970) |
| GA32-0021 | IBM 3803 Model 2 / 3420 Models 4, 6, 8 Magnetic Tape Subsystems Description | -1 (Mar 1974) |
| S229-6019 | IBM 3420/3803 Magnetic Tape Subsystem Reference Guide | -2 (Jan 1980) |
| A22-6866 | IBM 2400 Tape Units, 2803/2804 Tape Controls Component Description | -4 (Sep 1968) |
| GC35-0042 | IBM 3480 Magnetic Tape Subsystem Reference: Channel Commands, Status and Sense Bytes, and Error Recovery Procedures (the edition note on p. ix says "GA32-0042-4, July 1987"; cited by printed page, PDF page less 11) | -4 (Nov 1987) |
| A21-9033 | IBM 2540 Card Read Punch Component Description | -1 (1965) |
| GA24-3312 | IBM 2821 Control Unit Description | -9 (Oct 1982) |
| GA24-3073 | IBM 1403 Printer Component Description | -8 |
| GA24-3543 | IBM 3211 Printer and 3811 Control Unit Component Description | -0 (Jun 1970) |
| GX20-0406 | IBM Enterprise Systems Architecture/370 Reference Summary (the 3203's commands, p. 39) | -0 (Feb 1989) |
| SC33-6329 | IBM VSE/ESA Handbook (the 3203's sense bytes, B.2) | -00 (1997) |
| GC26-4056 | MVS/370 System Programming Library: Data Management (the 3203's UCS images, pp. 172, 173; its index byte, p. 181) | -1 (Oct 1983) |
| GC28-3830 | OS/VS2 System Programming Library: Data Management (the 3203's index byte, p. 140) | -4 (Oct 1981) |
| SC26-4567 | MVS/DFP 3.3 System Programming Reference (the 3203's index byte, 11.2.1) | -02 (Dec 1991) |
| SC24-5285 | VM/SP CP for System Programming, Release 5 (the 3203's buffers, pp. 195, 199) | -0 (Dec 1986) |
| GA22-7001 | IBM System/370 System Summary (the 3203, p. 7-43) | -6 (Dec 1976) |
| GA32-0039 | IBM Input/Output Device Summary (the 3203's speeds, p. 8-3203-1; its control unit, p. 8-3203-2) | -2 (Jul 1984) |
| GA21-9124 | IBM 3504/3505 Card Reader and 3525 Card Punch Subsystem | -5 (Oct 1974) |
| GA24-3550 | IBM 3215 Console Printer-Keyboard | -1 (Feb 1971) |
| GA24-3557 | IBM System/370 Model 145 Functional Characteristics: the console printer-keyboard (the 3215's commands, status and sense, pp. 13-20; HALT I/O, p. 47) | -3 (Aug 1972) |
| GA22-6942 | IBM System/370 Model 155 Functional Characteristics: the console I/O unit (pp. 30-34) | -1 (Jan 1971) |
| GA24-3552 | IBM 3210 Console Printer-Keyboard Component Description | -1 (Dec 1970) |
| A24-3474 | IBM 1050 Principles of Operation (covers the 1052 printer-keyboard) | -0 (May 1967) |
| GA23-0061 | IBM 3274 Control Unit Description and Programmer's Guide (also its printers, chapter 2) | -2 (Mar 1985) |
| SY27-0178 | IBM 3287 Printer Models 1 and 2 Maintenance Information | -2 |
| GA23-0059 | IBM 3270 Data Stream Programmer's Reference | -4 (Dec 1988); also -07 (1992) |
| GA23-0218 | IBM 3174 Functional Description (channel status, local non-SNA commands, query replies of the 3174) | -11 (Nov 1994) |
| GG24-3061 | 3174 Establishment Controller/Networking Server Installation Guide (ITSO; customization only, silent on channel status) | -05 (Nov 1994) |

## File formats (interoperability)

| Format | Source |
|---|---|
| CKD / CCKD DASD images | Hercules documentation (format description, not source code) |
| AWS / HET tape images | Hercules documentation |
| X'75', Hercules' TCP/IP instruction | Hercules' `tcpip.c`, `tcpip.h`, `x75.c`, `x75.h` (BSD license, Jason Paul Winter 2003-2010, Hyperion adaption Juergen Winkelmann 2019), and only these, read as the specification, as no IBM manual exists; with the fixes hyperion#864, hyperion#870, hyperion#875, hyperion#885 and hyperion#895 |
| CTCI's block format and behaviour | A black-box recording of SDL Hercules 4.9.1's `CTCI` with our own channel programs and a host peer on its tun interface; Hercules' User Reference V4.00 6.9.2 for its configuration; nsf370's documented framing (`include/nsfctcif.h`, `test/tstctcif.c`) for the guest's side. No Hercules source. The facts: [recordings.md](recordings.md) |
| CTCT, CTCE's wire and TCPNJE's | Black-box recordings of SDL Hercules 4.9.1 with our own channel programs, TCP partners of our own and, for TCPNJE, NJE38 and RSCS. No Hercules source. The facts: [recordings.md](recordings.md) |
