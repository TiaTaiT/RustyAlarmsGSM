# SIM800C-DS_Application Note _V1.00


| Document Title: | SIM800C-DS Application Note |
| --- | --- |
| Version: | 1.00 |
| Date: | 2015-07-30 |
| Status: | Release |
| Document Control ID: | SIM800C-DS_Application Note_V1.00 |

## Version History

| Date | Version | Description of change | Author |
| --- | --- | --- | --- |
| 2015-7-30 | 1.00 | Original | Yong.lu |

## Scope

This document describes what SIM800C-DS is and how to start with SIM800C-DS: the totally new module which supports Dual SIM Dual Standby function.


## 1. Introduction

SIM800C-DS supports Dual SIM Dual Standby function. There is only one modem (one BB/one RF) managing two SIM cards at the same time.

The network behaviors of the two SIM cards are totally independent. The Idle Services on both SIM cards are in parallel (paging reception, reselection...) which means that the two SIM cards can register to different network operators. And cell selection/cell reselection/paging monitoring can be observed on the two SIM cards.

Also module is able to do CS/PS calls on any of the two SIM cards. But only one connection (CS/PS) at a time AND no activity on other SIM is possible (either idle or not connected).

The main difference between SIM800C and SIM800C-DS:

- Protocol stack is duplicated on SIM800C-DS.

- New module creation for hardware SIM swap management on SIM800C-DS: DSCV.

- New AT commands to change default SIM card: AT+CDSDS.

- New AT commands to write IMEI for the second SIM card: AT+SIMEIDS.

- Some URC on the SIM card inserted to the second slot are appended with “DS” to indicate TE that this URC is from the second SIM card.


## 2. New AT Command

| Command | Description |
| --- | --- |
| AT+CDSDS | Select Default SIM |
| AT+SIMEIDS | Modify the second SIM card’s IMEI |
| AT+CSQDS | Query the signal quality of both SIM cards |
| AT+CREGDS | Query the network registration status of both SIM cards |
| AT+CGREGDS | Query the GPRS registration status of both SIM cards |
| AT+CGATTDS | Query the GPRS attachment status of both SIM cards |

### 2.1. AT+CDSDS Select default SIM


| Command | Command type | Response | Parameters description |
| :--- | :--- | :--- | :--- |
| `AT+CDSDS=?` | Test | `+CDSDS: (list of supported <SIM>s)`<br><br>`OK` | See Write Command (`<SIM>`: 1 = first SIM card, 2 = second SIM card) |
| `AT+CDSDS?` | Read | `+CDSDS: <default SIM card>,<the status of first SIM card>,<the status of second SIM card>`<br><br>`OK` | **`<default SIM card>`**:<br>- "SIM1": default SIM card is the first SIM card<br>- "SIM2": default SIM card is the second SIM card<br>**`<the status of first SIM card>`**:<br>- 0: The first SIM card is removed<br>- 1: The first SIM card is inserted<br>**`<the status of second SIM card>`**:<br>- 0: The second SIM card is removed<br>- 1: The second SIM card is inserted |
| `AT+CDSDS=<SIM>` | Write | `OK` Select the default SIM card. | **`<SIM>`**:<br>- 1: select the first SIM card<br>- 2: select the second SIM card |

### 2.2. AT+SIMEIDS Modify the second SIM card’s IMEI

| Command | Command type | Response | Parameters description |
| :--- | :--- | :--- | :--- |
| `AT+SIMEIDS?` | Read | `+SIMEIDS:<IMEI>`<br>`OK` | `<IMEI>`: 14 or 15 digits IMEI (See Write Command) |
| `AT+SIMEIDS=<IMEI>` | Write | `OK` (Writes the second SIM card’s IMEI) | `<IMEI>`: 14 or 15 digits IMEI |



### 2.3. AT+CSQDS Query the signal quality of both SIM cards

**Description:** Execution Command returns received signal strength indication `<rssi>` and channel bit error rate `<ber>` from the ME for both SIM cards. Test Command (`AT+CSQDS=?`) returns values supported by the TA.

| Command | Command type | Response | Parameters description |
| :--- | :--- | :--- | :--- |
| `AT+CSQDS` | Execution | `+CSQ: <rssi>,<ber>`<br>`+CSQDS: <rssi>,<ber>`<br>`OK`<br><br>*If error is related to ME functionality:*<br>`+CME ERROR: <err>` | **`<rssi>`**:<br>- 0: -115 dBm or less<br>- 1: -111 dBm<br>- 2...30: -110... -54 dBm<br>- 31: -52 dBm or greater<br>- 99: not known or not detectable<br>**`<ber>` (in percent)**:<br>- 0...7: As RXQUAL values in the table in GSM 05.08 [20] subclause 7.2.4<br>- 99: Not known or not detectable |

* **Reference:** 3GPP TS 27.007 [13]
* **Note:** This AT command is not controlled by `AT+CDSDS`.
  * `+CSQ`: Always returns the signal quality of SIM1.
  * `+CSQDS`: Always returns the signal quality of SIM2.


### 2.4. AT+CREGDS Query the network registration status of both SIM cards

| Command | Command type | Response | Parameters description |
| :--- | :--- | :--- | :--- |
| `AT+CREGDS?` | Read | TA returns the status of result code presentation and an integer `<stat>` which shows whether the network has currently indicated the registration of the ME. Location information elements `<lac>` and `<ci>` are returned only when `<n>=2` and ME is registered in the network.<br>`+CREG: <n>,<stat>[,<lac>,<ci>]`<br>`+CREGDS: <n>,<stat>[,<lac>,<ci>]`<br><br>`OK`<br><br>*If error is related to ME functionality:*<br>`+CME ERROR: <err>` | **`<n>`**:<br>- 0: Disable network registration unsolicited result code<br>- 1: Enable network registration unsolicited result code `+CREG: <stat>`<br>- 2: Enable network registration unsolicited result code with location information `+CREG: <stat>[,<lac>,<ci>]`<br>**`<stat>`**:<br>- 0: Not registered, ME is not currently searching a new operator to register to<br>- 1: Registered, home network<br>- 2: Not registered, but ME is currently searching a new operator to register to<br>- 3: Registration denied<br>- 4: Unknown<br>- 5: Registered, roaming<br>**`<lac>`**: String type (string should be included in quotation marks); two byte location area code in hexadecimal format<br>**`<ci>`**: String type (string should be included in quotation marks); two byte cell ID in hexadecimal format |

* **Reference:** 3GPP TS 27.007 [13]
* **Note:** This AT command is not controlled by `AT+CDSDS`.
  * `+CREG:` Always return the network registration status of SIM1.
  * `+CREGDS:` Always return the network registration status of SIM2.

### 2.5. AT+CGREGDS Query the GPRS registration status of both SIM cards

| Command | Command type | Response | Parameters description |
| :--- | :--- | :--- | :--- |
| `AT+CGREGDS?` | Read | `+CGREG: <n>,<stat>[,<lac>,<ci>]`<br>`+CGREGDS: <n>,<stat>[,<lac>,<ci>]`<br><br>`OK`<br><br>*If error is related to ME functionality:*<br>`+CME ERROR: <err>` | **`<n>`**:<br>- 0: Disable network registration unsolicited result code<br>- 1: Enable network registration unsolicited result code `+CGREG: <stat>`<br>- 2: Enable network registration and location information unsolicited result code `+CGREG: <stat>[,<lac>,<ci>]`<br>**`<stat>`**:<br>- 0: Not registered, ME is not currently searching an operator to register to. The GPRS service is disabled, the UE is allowed to attach for GPRS if requested by the user<br>- 1: Registered, home network<br>- 2: Not registered, but ME is currently trying to attach or searching an operator to register to. The GPRS service is enabled, but an allowable PLMN is currently not available. The UE will start a GPRS attach as soon as an allowable PLMN is available.<br>-3: Registration denied. The GPRS service is disabled, the UE is not allowed to attach for GPRS if it is requested by the user<br>- 4: Unknown<br>- 5: Registered, roaming<br>**`<lac>`**: String type (string should be included in quotation marks); two byte location area code in hexadecimal format (e.g. "00C3" equals 195 in decimal)<br>**`<ci>`**: String type (string should be included in quotation marks); two bytes cell ID in hexadecimal format |

* **Reference:** 3GPP TS 27.007 [13]
* **Note:** This AT command is not controlled by `AT+CDSDS`.
  * `+CGREG:` Always return GPRS registration status of SIM1.
  * `+CGREGDS:` Always return GPRS registration status of SIM2.

### 2.6. AT+CGATTDS Query the GPRS attachment status of both SIM cards

| Command | Command type | Response | Parameters description |
| :--- | :--- | :--- | :--- |
| `AT+CGATTDS?` | Read | `+CGATT: <state>`<br>`+CGATTDS: <state>`<br><br>`OK` | **`<state>`** Indicates the state of GPRS attachment:<br>- 0: Detached<br>- 1: Attached<br>- Other values are reserved |

* **Note:** This AT command is not controlled by `AT+CDSDS`.
  * `+CGATT:` Always return the GPRS attachment status of SIM1
  * `+CGATTDS:` Always return the GPRS attachment status of SIM2


## 3. URC Rule

In SIM800C-DS, Some URCs related to the second SIM card (inserted to SIM slot 2) will be appended with “DS”. For example:

Incoming call notification from SIM 1: RING

Incoming call notification from SIM 2: RINGDS

But there is no “DS” appended if the URC is reported by AT read command or AT test command. For example:

```
AT+CDSDS=1
OK
AT+CDSDS?
+CDSDS: SIM1,1,1

OK
AT+CPIN?
+CPIN: READY

OK
AT+CDSDS=2
OK
AT+CDSDS?
+CDSDS: SIM2,1,1

OK
AT+CPIN?
+CPIN: READY

OK
```

### 3.1. URC may appended with “DS”

Here is a list shows which URC may be appended with “DS”:

| Command set | URC on SIM slot 1 | URC on SIM slot 2 |
| --- | --- | --- |
| AT Commands According to GSM07.07 | RING | RINGDS |
| AT Commands According to GSM07.07 | MO RING | MO RINGDS |
| AT Commands According to GSM07.07 | MO CONNECTED | MO CONNECTEDDS |
| AT Commands According to GSM07.07 | +CCWA: | +CCWADS: |
| AT Commands According to GSM07.07 | +CLCC: | +CLCCDS: |
| AT Commands According to GSM07.07 | +CLIP: | +CLIPDS: |
| AT Commands According to GSM07.07 | +COLP: | +COLPDS: |
| AT Commands According to GSM07.07 | +CPIN: | +CPINDS: |
| AT Commands According to GSM07.07 | +CR: | +CRDS: |
| AT Commands According to GSM07.07 | +CRING: | +CRINGDS |
| AT Commands According to GSM07.07 | +CREG: | +CREGDS: |
| AT Commands According to GSM07.07 | +CGREG: | +CGREGDS: |
| AT Commands According to GSM07.07 | +CSSI: | +CSSIDS: |
| AT Commands According to GSM07.07 | +CSSU: | +CSSUDS: |
| AT Commands According to GSM07.05 | +CMTI: | +CMTIDS: |
| AT Commands According to GSM07.05 | +CMT: | +CMTDS: |
| AT Commands According to GSM07.05 | +CDS: | +CDSDS: |
| AT Commands for SIM Application Toolkit | +STKPCI: | +STKPCIDS: |
| AT Commands Special for SIMCom | +CSMINS: | +CSMINSDS: |
| AT Commands Special for SIMCom | +CDRIND: | +CDRINDDS: |
| AT Commands Special for SIMCom | +CSQN: | +CSQNDS: |
| AT Commands Special for SIMCom | Call Ready | Call Ready DS |

## 4. SIM800C-DS Use Cases

### 4.1. Outgoing call on second SIM card

| AT Command / Response | Description |
| :--- | :--- |
| `AT+CDSDS?`<br>`+CDSDS: SIM1,1,1`<br><br>`OK` | Query the current SIM card in use. |
| `AT+CDSDS=2`<br>`OK` | Select SIM card in SIM slot 2 |
| `AT+CDSDS?`<br>`+CDSDS: SIM2,1,1`<br><br>`OK` | Query the current SIM card in use to make sure the SIM resection is ok. |
| `ATD10086;`<br>`OK` | Dial a number. |
| `AT+CLCC`<br>`+CLCC: 1,0,0,0,0,"10086",129,""`<br><br>`OK` | |
| `ATH`<br>`OK` | Hang up the Call |

### 4.2. Incoming call on second SIM card

| AT Command / Response | Description |
| :--- | :--- |
| `AT+CLIP=1`<br>`OK` | Enable CLIP urc |
| `AT+CDSDS?`<br>`+CDSDS: SIM1,1,1`<br><br>`OK` | Query the current SIM card in use. |
| `RINGDS`<br><br>`+CLIPDS: "10086",129,"",,"",0` | Incoming call alert (URC) with caller ID on SIM 2 |
| `AT+CDSDS=2`<br>`OK` | Select SIM card in SIM slot 2 |
| `AT+CDSDS?`<br>`+CDSDS: SIM2,1,1`<br><br>`OK` | Query the current SIM card in use to make sure the SIM resection is ok.
| `ATA`<br>`OK` | Answer the call |
| `AT+CLCC`<br>`+CLCC: 1,0,0,0,0,"10086",129,""`<br><br>`OK` | |
| `ATH`<br>`OK` | Hang up the Call |

### 4.3. Some Special Cases

- Module can not respond to the call dialed to SIM2 if SIM1 is in calling process.

- Module can not dial another call out with SIM2 if SIM1 is in calling process.

- Module can not send out a SMS with SIM2 if SIM1 is in calling process.


## 5. Different AT Commands

### 5.1. AT+CMGS

SIM800C-DS does not support sending message by phonebook index or name.

### 5.2. AT+CMSS

SIM800C-DS does not support sending message from storage.

### 5.3. AT+CPMS

| SIM800C-DS | SIM800 |
| :--- | :--- |
| `AT+CPMS=?`<br>`+CPMS:`<br>`("SM","ME","MT"),("SM","ME","MT"),("SM","ME","MT")`<br><br>`OK` | `AT+CPMS=?`<br>`+CPMS:`<br>`("SM","ME","SM_P","ME_P","MT"),("SM","ME","SM_P","ME_P","MT"),("SM","ME","SM_P","ME_P","MT")`<br><br>`OK` |

Difference: SIM800C-DS supports three modes: "SM","ME","MT" but SIM800 supports "SM","ME","SM_P","ME_P","MT" modes.

## Appendix

### A. Related Documents

| SN | Document name |
| --- | --- |
| [1] | SIM800 Series_AT Command Manual |
| [2] | SIM800C-DS_Hardware Design |

### B. Terms and Abbreviations

| Abbreviations | Description |
| --- | --- |
| DS | Dual SIM |
| DSDS | Dual SIM Dual Standby |
| BB | Baseband |
| RF | Radio Frequency |
| CS | Circuit Switch |
| PS | Packet Switch |
| IMEI | International Mobile Equipment Identity |
| URC | Unsolicited Result Code |
