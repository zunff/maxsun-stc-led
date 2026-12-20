/*
 * Intel ACPI Component Architecture
 * AML/ASL+ Disassembler version 20260408 (32-bit version)
 * Copyright (c) 2000 - 2026 Intel Corporation
 * 
 * Disassembling to symbolic ASL+ operators
 *
 * Disassembly of STCARGB.aml
 *
 * Original Table Header:
 *     Signature        "SSDT"
 *     Length           0x000000CE (206)
 *     Revision         0x02
 *     Checksum         0x08
 *     OEM ID           "ALASKA"
 *     OEM Table ID     "STCARGB"
 *     OEM Revision     0x00001000 (4096)
 *     Compiler ID      "INTL"
 *     Compiler Version 0x20200717 (538969879)
 */
DefinitionBlock ("", "SSDT", 2, "ALASKA", "STCARGB", 0x00001000)
{
    External (_SB_.PC00.I2C0, DeviceObj)

    Scope (\_SB.PC00.I2C0)
    {
        Device (STCU)
        {
            Name (_HID, "STC0001")  // _HID: Hardware ID
            Name (_UID, One)  // _UID: Unique ID
            Method (_STA, 0, NotSerialized)  // _STA: Status
            {
                Return (0x0F)
            }

            Method (_CRS, 0, NotSerialized)  // _CRS: Current Resource Settings
            {
                Name (RBUF, Buffer (0x46)
                {
                    /* 0000 */  0x8E, 0x1E, 0x00, 0x02, 0x00, 0x01, 0x02, 0x00,  // ........
                    /* 0008 */  0x00, 0x01, 0x06, 0x00, 0xA0, 0x86, 0x01, 0x00,  // ........
                    /* 0010 */  0x43, 0x00, 0x5C, 0x5F, 0x53, 0x42, 0x2E, 0x50,  // C.\_SB.P
                    /* 0018 */  0x43, 0x30, 0x30, 0x2E, 0x49, 0x32, 0x43, 0x30,  // C00.I2C0
                    /* 0020 */  0x00, 0x8C, 0x20, 0x00, 0x01, 0x00, 0x01, 0x00,  // .. .....
                    /* 0028 */  0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x17,  // ........
                    /* 0030 */  0x00, 0x00, 0x19, 0x00, 0x23, 0x00, 0x00, 0x00,  // ....#...
                    /* 0038 */  0x00, 0x00, 0x5C, 0x5F, 0x53, 0x42, 0x2E, 0x47,  // ..\_SB.G
                    /* 0040 */  0x50, 0x49, 0x30, 0x00, 0x79, 0x00               // PI0.y.
                })
                Return (RBUF) /* \_SB_.PC00.I2C0.STCU._CRS.RBUF */
            }
        }
    }
}

