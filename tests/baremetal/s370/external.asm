*
* External interruptions (S/370, BC mode): SIGNAL PROCESSOR external
* call and emergency signal to this CPU, the clock comparator and the
* CPU timer, each when enabled by its subclass mask in CR0, also in an
* enabled wait; STORE CLOCK, STORE CLOCK COMPARATOR, STORE CPU TIMER.
*
* Copyright (c) 2026 The Ferrite authors. MIT license.
*
* GA22-7000-10: external interruptions (pp. 6-9 to 6-12), the TOD
* clock, clock comparator and CPU timer (pp. 4-23 to 4-29), SIGP
* (pp. 4-38 to 4-44, 10-45).
*
EXTERNAL TBEGIN
         MVC   X'58'(8),EXTPSW         Our external handler
         STCTL 0,0,CR0
         NI    CR0+3,X'1F'             No interval timer, interrupt
         LCTL  0,0,CR0                 key or external signal
         STAP  CPUADDR
*
* 1: STORE CLOCK twice: the clock is set (cc 0) and advances.
         TCASE 1
         STCK  CLOCK1
         TCHKCC 0
         STCK  CLOCK2
         CLC   CLOCK2,CLOCK1
         TCHKCC 2
*
* 2: External call to this CPU: pending until enabled by CR0 bit 18,
* then code X'1202'.
         TCASE 2
         SR    1,1
         LH    5,CPUADDR
         SIGP  1,5,2                   External call
         TCHKCC 0
         SSM   =X'01'                  External mask: CR0 still masks it
         SSM   =X'00'
         TCHKS CODE,2,=H'0'
         OI    CR0+2,X'20'             Bit 18
         LCTL  0,0,CR0
         SSM   =X'01'
         SSM   =X'00'
         TCHKS CODE,2,=X'1202'
*
* 3: Emergency signal: code X'1201'.
         TCASE 3
         XC    CODE,CODE
         SIGP  1,5,3
         TCHKCC 0
         OI    CR0+2,X'40'             Bit 17
         LCTL  0,0,CR0
         SSM   =X'01'
         SSM   =X'00'
         TCHKS CODE,2,=X'1201'
*
* 4: SIGP to a CPU that does not exist: cc 3.
         TCASE 4
         LA    6,7
         SIGP  1,6,1
         TCHKCC 3
*
* 5: The clock comparator in the past: code X'1004'. The handler
* sets it to all ones.
         TCASE 5
         XC    CODE,CODE
         OI    CR0+2,X'08'             Bit 20
         LCTL  0,0,CR0
         SCKC  ZERO
         SSM   =X'01'
         SSM   =X'00'
         TCHKS CODE,2,=X'1004'
         STCKC CLOCK1
         TCHKS CLOCK1,8,=X'FFFFFFFFFFFFFF00'
*
* 6: A negative CPU timer: code X'1005'. The handler sets it to the
* maximum.
         TCASE 6
         XC    CODE,CODE
         OI    CR0+2,X'04'             Bit 21
         LCTL  0,0,CR0
         SPT   ONES
         SSM   =X'01'
         SSM   =X'00'
         TCHKS CODE,2,=X'1005'
*
* 7: The clock comparator one millisecond ahead, in an enabled wait.
         TCASE 7
         XC    CODE,CODE
         STCK  CLOCK1
         LM    2,3,CLOCK1
         AL    3,=X'003E8000'          1000 microseconds (bit 51)
         BC    12,*+8
         LA    2,1(2)
         STM   2,3,CLOCK1
         SR    2,2                     No clock values in registers:
         SR    3,3                     the harness compares them
         SCKC  CLOCK1
         LPSW  WAITPSW
T7W      TCHKS CODE,2,=X'1004'
*
* 8: The CPU timer one millisecond ahead, in an enabled wait. The
* handler sets it to the maximum, from where it decreases.
         TCASE 8
         XC    CODE,CODE
         SPT   MILLI
         LPSW  WAIT8PSW
T8W      TCHKS CODE,2,=X'1005'
         STPT  CLOCK1
         CLC   CLOCK1,MAXPOS
         TCHKCC 1                      Lower
         TEND
*
* The external handler: records the code and the CPU address, makes
* the clock comparator and the CPU timer pending no more, and resumes
* without the wait state.
EXTH     MVC   CODE,X'1A'              BC mode: code in the old PSW
         SCKC  ONES
         SPT   MAXPOS
         MVC   EXTOLD,X'18'
         NI    EXTOLD,X'00'            Disabled
         NI    EXTOLD+1,X'FD'          Not waiting
         LPSW  EXTOLD
         DS    0D
EXTPSW   DC    X'00000000',A(EXTH)
WAITPSW  DC    X'01020000',A(T7W)      External mask, wait
WAIT8PSW DC    X'01020000',A(T8W)
EXTOLD   DC    D'0'
CLOCK1   DC    D'0'
CLOCK2   DC    D'0'
ZERO     DC    D'0'
ONES     DC    X'FFFFFFFFFFFFFFFF'
MAXPOS   DC    X'7FFFFFFFFFFFFFFF'
MILLI    DC    X'00000000003E8000'
CR0      DC    F'0'
CODE     DC    H'0'
CPUADDR  DC    H'0'
         END
