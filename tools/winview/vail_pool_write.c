// SPDX-License-Identifier: GPL-2.0-only
/* B5 producer: write host-triggered complete 1080p frames into a fixed-slot WSLg VAIL section. */
#define _GNU_SOURCE
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/vm_sockets.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/time.h>
#include "vail_pool.h"

static volatile sig_atomic_t quit;

static void on_signal(int signal_number)
{
	quit = signal_number;
}

static uint64_t monotonic_ns(void)
{
	struct timespec ts;
	if (clock_gettime(CLOCK_MONOTONIC, &ts)) {
		perror("clock_gettime");
		exit(1);
	}
	return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

static void write_slot(struct vail_pool_slot_header *slot, uint64_t frame)
{
	uint32_t version = __atomic_load_n(&slot->seqlock, __ATOMIC_RELAXED);
	__atomic_store_n(&slot->seqlock, version + 1, __ATOMIC_RELEASE);
	slot->frame_seq = frame;
	slot->payload_words = VAIL_POOL_PAYLOAD_WORDS;
	volatile uint32_t *payload = (volatile uint32_t *)(slot + 1);
	for (uint32_t i = 0; i < VAIL_POOL_PAYLOAD_WORDS; i++)
		payload[i] = vail_pool_payload_word(frame, slot->slot_index, i);
	slot->publish_monotonic_ns = monotonic_ns();
	__atomic_store_n(&slot->seqlock, version + 2, __ATOMIC_RELEASE);
}

static int socket_read_all(int fd, void *buffer, size_t size)
{
	unsigned char *p = buffer;
	while (size) {
		ssize_t n = recv(fd, p, size, 0);
		if (n < 0 && errno == EINTR)
			continue;
		if (n <= 0)
			return -1;
		p += n;
		size -= (size_t)n;
	}
	return 0;
}

static int accept_control_vsock(uint32_t port)
{
	int listener = socket(AF_VSOCK, SOCK_STREAM, 0);
	struct sockaddr_vm address = { .svm_family = AF_VSOCK, .svm_cid = VMADDR_CID_ANY, .svm_port = port };
	if (listener < 0 || bind(listener, (struct sockaddr *)&address, sizeof(address)) < 0 || listen(listener, 1) < 0) {
		perror("vail-pool-write: AF_VSOCK listen");
		if (listener >= 0)
			close(listener);
		return -1;
	}
	struct pollfd pfd = { .fd = listener, .events = POLLIN };
	int ready;
	do {
		ready = poll(&pfd, 1, 30000);
	} while (ready < 0 && errno == EINTR && !quit);
	if (ready != 1) {
		fprintf(stderr, "vail-pool-write: AF_VSOCK control accept timeout/error\n");
		close(listener);
		return -1;
	}
	int client = accept(listener, NULL, NULL);
	close(listener);
	if (client < 0) {
		perror("vail-pool-write: AF_VSOCK accept");
		return -1;
	}
	struct timeval timeout = { .tv_sec = 30, .tv_usec = 0 };
	setsockopt(client, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout));
	printf("VAIL_POOL_CONTROL_CONNECTED port=%u\n", port);
	fflush(stdout);
	return client;
}

int main(int argc, char **argv)
{
	if (argc != 5) {
		fprintf(stderr, "usage: vail-pool-write DIRECTORY {GUID} SLOTS VSOCK_PORT\n");
		return 2;
	}
	const char *directory = argv[1];
	const char *name = argv[2];
	unsigned long slots = strtoul(argv[3], NULL, 0);
	unsigned long vsock_port = strtoul(argv[4], NULL, 0);
	if (strlen(name) != 38 || name[0] != '{' || name[37] != '}') {
		fprintf(stderr, "vail-pool-write: name must be {GUID}\n");
		return 2;
	}
	for (int i = 1; i < 37; i++) {
		if (!isxdigit((unsigned char)name[i]) && name[i] != '-') {
			fprintf(stderr, "vail-pool-write: invalid GUID\n");
			return 2;
		}
	}
	if (slots < 1 || slots > 4 || vsock_port < 1024 || vsock_port > 65535) {
		fprintf(stderr, "vail-pool-write: SLOTS=1..4 VSOCK_PORT=1024..65535\n");
		return 2;
	}
	char path[4096];
	if (snprintf(path, sizeof(path), "%s/%s", directory, name) >= (int)sizeof(path)) {
		fprintf(stderr, "vail-pool-write: path is too long\n");
		return 2;
	}
	int fd = open(path, O_CREAT | O_EXCL | O_RDWR, S_IRUSR | S_IWUSR);
	if (fd < 0) {
		fprintf(stderr, "vail-pool-write: open %s: %s\n", path, strerror(errno));
		return 1;
	}
	size_t data_bytes = VAIL_POOL_GLOBAL_BYTES + slots * (size_t)VAIL_POOL_SLOT_BYTES;
	/* WSLg's allocator uses page-rounded sizes; the VAIL fallocate path requires the same. */
	size_t pool_bytes = (data_bytes + 4095) & ~(size_t)4095;
	if (fallocate(fd, 0, 0, (off_t)pool_bytes)) {
		fprintf(stderr, "vail-pool-write: fallocate: %s\n", strerror(errno));
		close(fd);
		return 1;
	}
	unsigned char *pool = mmap(NULL, pool_bytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (pool == MAP_FAILED) {
		fprintf(stderr, "vail-pool-write: mmap: %s\n", strerror(errno));
		close(fd);
		return 1;
	}
	memset(pool, 0, pool_bytes);
	struct vail_pool_global *global = (struct vail_pool_global *)pool;
	global->magic = VAIL_POOL_MAGIC;
	global->version = VAIL_POOL_VERSION;
	global->slots = (uint32_t)slots;
	global->width = VAIL_POOL_WIDTH;
	global->height = VAIL_POOL_HEIGHT;
	global->stride = VAIL_POOL_STRIDE;
	global->slot_bytes = VAIL_POOL_SLOT_BYTES;
	global->payload_bytes = VAIL_POOL_PAYLOAD_BYTES;
	for (uint32_t i = 0; i < slots; i++) {
		struct vail_pool_slot_header *slot =
			(struct vail_pool_slot_header *)(pool + VAIL_POOL_GLOBAL_BYTES + i * (size_t)VAIL_POOL_SLOT_BYTES);
		slot->slot_index = i;
		write_slot(slot, 0);
	}
	struct sigaction action = { 0 };
	action.sa_handler = on_signal;
	sigaction(SIGINT, &action, NULL);
	sigaction(SIGTERM, &action, NULL);
	signal(SIGPIPE, SIG_IGN);
	__atomic_store_n(&global->ready, 1, __ATOMIC_RELEASE);
	printf("VAIL_POOL_READY name=%s slots=%lu pool_bytes=%zu payload_bytes=%u\n", name, slots, pool_bytes,
	       VAIL_POOL_PAYLOAD_BYTES);
	fflush(stdout);
	int control = accept_control_vsock((uint32_t)vsock_port);
	if (control < 0) {
		__atomic_store_n(&global->stop, 1, __ATOMIC_RELEASE);
		munmap(pool, pool_bytes);
		close(fd);
		return 1;
	}
	uint64_t started = monotonic_ns();
	uint64_t expected = 1, published = 0, pending = 0, ack_ok = 0, ack_rejected = 0, merged = 0;
	uint64_t busy[4] = { 0, 0, 0, 0 };
	uint32_t next_slot = 0;
	uint64_t stall_started = 0, stall_ns = 0;
	int result = 0;
	for (;;) {
		int free_slot = -1;
		for (uint32_t k = 0; k < slots; k++) {
			uint32_t i = (next_slot + k) % slots;
			if (!busy[i]) {
				free_slot = (int)i;
				break;
			}
		}
		if (pending && free_slot >= 0) {
			struct vail_pool_slot_header *slot = (struct vail_pool_slot_header *)(
				pool + VAIL_POOL_GLOBAL_BYTES + (size_t)free_slot * VAIL_POOL_SLOT_BYTES);
			write_slot(slot, pending);
			busy[free_slot] = pending;
			next_slot = ((uint32_t)free_slot + 1) % slots;
			__atomic_store_n(&global->latest_frame, pending, __ATOMIC_RELEASE);
			published++;
			pending = 0;
			free_slot = -1;
		}
		if (pending && free_slot < 0) {
			if (!stall_started)
				stall_started = monotonic_ns();
		} else if (stall_started) {
			stall_ns += monotonic_ns() - stall_started;
			stall_started = 0;
		}
		struct pollfd pfd = { .fd = control, .events = POLLIN };
		int ready = poll(&pfd, 1, 1);
		if (ready < 0 && errno == EINTR)
			continue;
		if (ready < 0) {
			perror("vail-pool-write: control poll");
			result = 1;
			break;
		}
		if (!ready)
			continue;
		struct vail_control_message message;
		if (socket_read_all(control, &message, sizeof(message))) {
			fprintf(stderr, "vail-pool-write: control closed before STOP\n");
			result = 1;
			break;
		}
		if (message.type == VAIL_CONTROL_STOP)
			break;
		if (message.type == VAIL_CONTROL_TRIGGER) {
			if (message.frame != expected) {
				fprintf(stderr, "vail-pool-write: expected trigger %llu, got %llu\n",
					(unsigned long long)expected, (unsigned long long)message.frame);
				result = 1;
				break;
			}
			expected++;
			free_slot = -1;
			for (uint32_t i = 0; i < slots; i++) {
				if (!busy[i]) {
					free_slot = (int)i;
					break;
				}
			}
			if (free_slot < 0) {
				if (pending)
					merged++;
				pending = message.frame;
			} else {
				struct vail_pool_slot_header *slot = (struct vail_pool_slot_header *)(
					pool + VAIL_POOL_GLOBAL_BYTES + (size_t)free_slot * VAIL_POOL_SLOT_BYTES);
				write_slot(slot, message.frame);
				busy[free_slot] = message.frame;
				next_slot = ((uint32_t)free_slot + 1) % slots;
				__atomic_store_n(&global->latest_frame, message.frame, __ATOMIC_RELEASE);
				published++;
			}
			continue;
		}
		if (message.type == VAIL_CONTROL_ACK) {
			if (message.slot < slots && message.frame && busy[message.slot] == message.frame) {
				busy[message.slot] = 0;
				ack_ok++;
			} else {
				ack_rejected++;
			}
			continue;
		}
		fprintf(stderr, "vail-pool-write: unknown control type %u\n", message.type);
		result = 1;
		break;
	}
	if (stall_started)
		stall_ns += monotonic_ns() - stall_started;
	if (pending)
		merged++;
	uint64_t finished = monotonic_ns();
	__atomic_store_n(&global->stop, 1, __ATOMIC_RELEASE);
	uint32_t busy_mask = 0;
	for (uint32_t i = 0; i < slots; i++)
		if (busy[i])
			busy_mask |= 1u << i;
	printf("VAIL_POOL_DONE triggers=%llu published=%llu ack_ok=%llu ack_rejected=%llu merged=%llu "
	       "stall_ms=%.3f busy_mask=%#x guest_elapsed_ms=%.3f result=%d\n",
	       (unsigned long long)(expected - 1), (unsigned long long)published, (unsigned long long)ack_ok,
	       (unsigned long long)ack_rejected, (unsigned long long)merged, stall_ns / 1e6, busy_mask,
	       (finished - started) / 1e6, result);
	fflush(stdout);
	close(control);
	munmap(pool, pool_bytes);
	close(fd);
	return result;
}
