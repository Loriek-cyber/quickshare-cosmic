import { Visibility } from '@martichou/core_lib/bindings/Visibility';
import { TauriVM } from './helper/ParamsHelper';
import { autostartKey, DisplayedItem, downloadPathKey, numberToVisibility, realcloseKey, startminimizedKey, stateToDisplay, visibilityKey, visibilityToNumber } from './types';
import { SendInfo } from '@martichou/core_lib/bindings/SendInfo';
import { ChannelMessage } from '@martichou/core_lib/bindings/ChannelMessage';
import { ChannelAction } from '@martichou/core_lib';
import { gt } from 'semver';

function _displayedItems(vm: TauriVM): Array<DisplayedItem> {
	const ndisplayed = new Array<DisplayedItem>();

	// Prefer Wi-Fi LAN over BLE when the same device name appears on both transports
	const wifiNames = new Set(
		vm.endpointsInfo
			.filter((el) => el.ip && el.port && el.name)
			.map((el) => el.name!.toLowerCase())
	);

	vm.endpointsInfo.forEach((el) => {
		const isBle = !el.ip || !el.port || el.id.startsWith('ble://') || Boolean(el.ble_addr);
		if (isBle && el.name && wifiNames.has(el.name.toLowerCase())) {
			return;
		}
		const idx = ndisplayed.findIndex((nel) => el.id == nel.id);
		if (idx !== -1) return;

		ndisplayed.push({
			id: el.id,
			name: el.name ?? 'Unknown',
			deviceType: el.rtype ?? 'Unknown',
			endpoint: true,
			isBle,
			isPersonal: Boolean(el.is_personal),
			accountName: el.account_name ?? undefined,
		});
	});

	vm.requests.filter((el) => stateToDisplay.includes(el.state ?? 'Initial')).forEach((el) => {
		const idx = ndisplayed.findIndex((nel) => el.id == nel.id);
		const elem: DisplayedItem = {
			id: el.id,
			name: el.meta?.source?.name ?? 'Unknown',
			deviceType: el.meta?.source?.device_type ?? 'Unknown',
			endpoint: false,
			rtype: el.rtype ?? undefined,
			isBle: el.id.startsWith('ble'),
			isPersonal: Boolean(el.meta?.is_personal),

			state: el.state ?? undefined,
			pin_code: el.meta?.pin_code ?? undefined,
			destination: el.meta?.destination ?? undefined,
			files: el.meta?.files ?? undefined,
			text_description: el.meta?.text_description ?? undefined,
			text_payload: el.meta?.text_payload ?? undefined,
			text_type: el.meta?.text_type ?? undefined,
			ack_bytes: (el.meta?.ack_bytes as number | undefined) ?? undefined,
			total_bytes: (el.meta?.total_bytes as number | undefined) ?? undefined,
		};

		if (idx !== -1) {
			ndisplayed.splice(idx, 1, elem);
		} else {
			ndisplayed.push(elem)
		}
	});

	return ndisplayed;
}

async function setAutoStart(vm: TauriVM, autostart: boolean) {
	if (autostart) {
		await vm.enable();
	} else {
		await vm.disable();
	}

	await vm.store.set(autostartKey, autostart);
	await vm.store.save();
	vm.autostart = autostart;
}

async function applyAutoStart(vm: TauriVM) {
	vm.autostart = await vm.store.get(autostartKey) ?? false;

	if (vm.autostart) {
		await vm.enable();
	} else {
		await vm.disable();
	}
}

async function setRealClose(vm: TauriVM, realclose: boolean) {
	await vm.store.set(realcloseKey, realclose);
	await vm.store.save();
	vm.realclose = realclose;
}

async function getRealclose(vm: TauriVM) {
	vm.realclose = await vm.store.get(realcloseKey) ?? false;
}

async function setStartMinimized(vm: TauriVM, startminimized: boolean) {
	await vm.store.set(startminimizedKey, startminimized);
	await vm.store.save();
	vm.startminimized = startminimized;
}

async function getStartMinimized(vm: TauriVM) {
	vm.startminimized = await vm.store.get(startminimizedKey) ?? false;
}

async function setVisibility(vm: TauriVM, visibility: Visibility) {
	await vm.invoke('change_visibility', { message: visibility });
	await vm.store.set(visibilityKey, visibilityToNumber[visibility]);
	await vm.store.save();
	vm.visibility = visibility;
}

async function getVisibility(vm: TauriVM) {
	vm.visibility = numberToVisibility[(await vm.store.get(visibilityKey) ?? 0) as number];
}

async function invertVisibility(vm: TauriVM) {
	if (vm.visibility === 'Temporarily') {
		return;
	}

	if (vm.visibility === 'Visible') {
		return await vm.setVisibility(vm, 'Invisible');
	}

	return await vm.setVisibility(vm, 'Visible');
}

async function clearSending(vm: TauriVM, ) {
	await vm.invoke('stop_discovery');
	vm.outboundPayload = undefined;
	vm.discoveryRunning = false;
	vm.endpointsInfo = [];
}

function removeRequest(vm: TauriVM, id: string) {
	const idx = vm.requests.findIndex((el) => el.id === id);

	if (idx !== -1) {
		vm.requests.splice(idx, 1);
	}
}

const ACTIVE_OUTBOUND_STATES = new Set(['SentUkeyClientInit', 'SentIntroduction', 'SendingFiles']);

async function sendInfo(vm: TauriVM, eid: string) {
	if (vm.outboundPayload === undefined) return;

	const ei = vm.endpointsInfo.find((el) => el.id === eid);
	if (!ei) return;

	const targetName = (ei.name ?? '').trim().toLowerCase();
	const alreadySending = vm.requests.some((req) => {
		if (!req.state || !ACTIVE_OUTBOUND_STATES.has(req.state)) return false;
		if (req.id === ei.id) return true;
		const reqName = (req.meta?.source?.name ?? '').trim().toLowerCase();
		return targetName.length > 0 && reqName === targetName;
	});
	if (alreadySending) return;

	const isBle = !ei.ip || !ei.port || ei.id.startsWith('ble://');
	if (!isBle && (!ei.ip || !ei.port)) return;

	const payload = vm.outboundPayload;
	const msg: SendInfo = {
		id: ei.id,
		name: ei.name ?? 'Unknown',
		addr: isBle ? (ei.ble_addr ?? ei.id) : (ei.ip + ":" + ei.port),
		ob: payload,
		ble: isBle,
	};

	// Immediately clear selection, stop discovery (releasing BLE/mDNS radio
	// before transfer starts), and insert an optimistic connecting entry so
	// double-clicks or delayed BLE connects can never enqueue a second send.
	vm.outboundPayload = undefined;
	vm.discoveryRunning = false;
	vm.endpointsInfo = [];

	const optimistic: ChannelMessage = {
		id: ei.id,
		direction: 'LibToFront',
		action: null,
		rtype: 'Outbound',
		state: 'SentUkeyClientInit',
		meta: {
			id: ei.id,
			source: {
				name: ei.name ?? 'Unknown',
				device_type: ei.rtype ?? 'Unknown',
			},
			pin_code: null,
			destination: null,
			files: payload.Files,
			text_type: null,
			text_description: null,
			text_payload: null,
			total_bytes: 0 as unknown as bigint,
			ack_bytes: 0 as unknown as bigint,
			is_personal: ei.is_personal ?? null,
		},
	};
	const existingIdx = vm.requests.findIndex((el) => el.id === ei.id);
	if (existingIdx !== -1) {
		vm.requests.splice(existingIdx, 1, optimistic);
	} else {
		vm.requests.push(optimistic);
	}

	try {
		await vm.invoke('stop_discovery');
	} catch (e) {
		console.warn('stop_discovery failed before send', e);
	}

	try {
		await vm.invoke('send_payload', { message: msg });
	} catch (e) {
		console.error('send_payload failed', e);
		const idx = vm.requests.findIndex((el) => el.id === ei.id);
		if (idx !== -1) {
			vm.requests.splice(idx, 1, { ...optimistic, state: 'Disconnected' });
		}
	}
}

async function sendCmd(vm: TauriVM, id: string, action: ChannelAction) {
	const cm: ChannelMessage = {
		id: id,
		direction: 'FrontToLib',
		action: action,
		meta: null,
		state: null,
		rtype: null,
	};
	console.log("js2rs:", cm);

	await vm.invoke('send_to_rs', { message: cm });
}

function blured() {
	(document.activeElement as any).blur();
}

function getProgress(item: DisplayedItem): string {
	const value = item.ack_bytes! / item.total_bytes! * 100;
	return `--progress: ${value}`;
}

async function setDownloadPath(vm: TauriVM, dest: string) {
	await vm.invoke('change_download_path', { message: dest });
	await vm.store.set(downloadPathKey, dest);
	await vm.store.save();
	vm.downloadPath = dest;
}

async function getDownloadPath(vm: TauriVM) {
	vm.downloadPath = await vm.store.get(downloadPathKey) ?? undefined;
}

async function getLatestVersion(vm: TauriVM) {
	try {
		const response = await fetch('https://api.github.com/repos/martichou/rquickshare/releases/latest');
		if (!response.ok) {
			throw new Error(`Error: ${response.status} ${response.statusText}`);
		}
		const data = await response.json();
		const new_version = data.tag_name.substring(1);
		console.log(`Latest version: ${vm.version} vs ${new_version}`);

		if (vm.version && gt(new_version, vm.version)) {
			vm.new_version = new_version;
		}
	} catch (err) {
		console.error(err);
	}
}

// Default export
export const utils = {
	_displayedItems,
	setAutoStart,
	applyAutoStart,
	setRealClose,
	getRealclose,
	setVisibility,
	getVisibility,
	invertVisibility,
	clearSending,
	removeRequest,
	sendInfo,
	sendCmd,
	blured,
	getProgress,
	setDownloadPath,
	getDownloadPath,
	getLatestVersion,
	setStartMinimized,
	getStartMinimized
};
export type UtilsType = typeof utils;