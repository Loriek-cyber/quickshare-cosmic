import { describe, it, expect, vi } from 'vitest';
import { utils } from '../../src/vue_lib/utils';
import type { TauriVM } from '../../src/vue_lib/helper/ParamsHelper';
import type { EndpointInfo } from '@martichou/core_lib/bindings/EndpointInfo';

function createMockVM(endpoints: EndpointInfo[], files: string[]) {
	const invoke = vi.fn().mockResolvedValue(undefined);
	const vm = {
		outboundPayload: { Files: files },
		discoveryRunning: true,
		endpointsInfo: [...endpoints],
		requests: [],
		toDelete: [],
		invoke,
	} as unknown as TauriVM;
	return { vm, invoke };
}

describe('sendInfo duplicate-send protection', () => {
	const bleEndpoint: EndpointInfo = {
		fullname: '',
		id: 'ble://S23 di Arjel',
		name: 'S23 di Arjel',
		ip: null,
		port: null,
		rtype: 'Phone',
		present: true,
		ble_addr: 'DC:C4:9C:52:02:EE',
		ble_psm: null,
		is_personal: false,
		account_name: null,
	};

	it('sends payload only once on rapid double-click and immediately shows connecting state', async () => {
		const { vm, invoke } = createMockVM([bleEndpoint], ['/tmp/large.mp4']);

		// Trigger two concurrent clicks (double-click before first invoke resolves)
		await Promise.all([
			utils.sendInfo(vm, bleEndpoint.id),
			utils.sendInfo(vm, bleEndpoint.id),
		]);

		const sendCalls = invoke.mock.calls.filter(([cmd]) => cmd === 'send_payload');
		const stopCalls = invoke.mock.calls.filter(([cmd]) => cmd === 'stop_discovery');
		expect(sendCalls).toHaveLength(1);
		expect(stopCalls).toHaveLength(1);
		expect(vm.outboundPayload).toBeUndefined();
		expect(vm.discoveryRunning).toBe(false);
		expect(vm.endpointsInfo).toHaveLength(0);

		const displayed = utils._displayedItems(vm);
		expect(displayed).toHaveLength(1);
		expect(displayed[0].state).toBe('SentUkeyClientInit');
		expect(displayed[0].endpoint).toBe(false);
		expect(displayed[0].rtype).toBe('Outbound');
	});

	it('blocks a second send to the same device name across transports while active', async () => {
		const wifiEndpoint: EndpointInfo = {
			fullname: 'test._FC9F5ED42C8A._tcp.local.',
			id: '10.89.56.33:53601',
			name: 'S23 di Arjel',
			ip: '10.89.56.33',
			port: '53601',
			rtype: 'Phone',
			present: true,
			ble_addr: null,
			ble_psm: null,
			is_personal: false,
			account_name: null,
		};
		const { vm, invoke } = createMockVM([bleEndpoint], ['/tmp/a.bin']);
		await utils.sendInfo(vm, bleEndpoint.id);

		// Even if a new payload & Wi-Fi endpoint appear while BLE transfer is still active
		vm.outboundPayload = { Files: ['/tmp/b.bin'] };
		vm.endpointsInfo = [wifiEndpoint];
		await utils.sendInfo(vm, wifiEndpoint.id);

		const sendCalls = invoke.mock.calls.filter(([cmd]) => cmd === 'send_payload');
		expect(sendCalls).toHaveLength(1);
	});

	it('marks optimistic entry Disconnected if send_payload rejects', async () => {
		const { vm, invoke } = createMockVM([bleEndpoint], ['/tmp/fail.bin']);
		invoke.mockImplementation(async (cmd: string) => {
			if (cmd === 'send_payload') throw new Error('channel closed');
		});

		await utils.sendInfo(vm, bleEndpoint.id);
		expect(vm.requests).toHaveLength(1);
		expect(vm.requests[0].state).toBe('Disconnected');
	});
});
