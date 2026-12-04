// SPDX-License-Identifier: GPL-2.0-only
/* Relay real viewer-link frames into an ACK-owned two-slot WSLg VAIL pool. */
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
#include "viewer_link.h"
#include "vail_pool.h"

static volatile sig_atomic_t quit;

static void on_signal(int signal_number)
{
	quit = signal_number;
}

static uint64_t monotonic_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

static uid_t run_owner(int instance)
{
	char path[64], suffix[12] = "";
	struct stat st;
	if (instance)
		snprintf(suffix, sizeof(suffix), "%d", instance);
	snprintf(path, sizeof(path), "/dev/beringia-gpu%s", suffix);
	if (stat(path, &st) == 0)
		return st.st_uid;
	return getuid();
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
		perror("vail-relay: AF_VSOCK listen");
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
		fprintf(stderr, "vail-relay: AF_VSOCK accept timeout/error\n");
		close(listener);
		return -1;
	}
	int client = accept(listener, NULL, NULL);
	close(listener);
	if (client < 0) {
		perror("vail-relay: AF_VSOCK accept");
		return -1;
	}
	struct timeval timeout = { .tv_sec = 30, .tv_usec = 0 };
	setsockopt(client, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout));
	printf("vail-relay: Windows ACK channel connected\n");
	fflush(stdout);
	return client;
}

int main(int argc, char **argv)
{
	const char *mount_path = "/tmp/beringia-vail-relay-mnt";
	const char *link = NULL;
	const char *object_root = NULL;
	const char *vm_id = NULL;
	int instance = 0, port = 47839, connect_timeout = 60, attach_timeout = 60;
	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--mount") && i + 1 < argc)
			mount_path = argv[++i];
		else if (!strcmp(argv[i], "--link") && i + 1 < argc)
			link = argv[++i];
		else if (!strcmp(argv[i], "--port") && i + 1 < argc)
			port = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--connect-timeout") && i + 1 < argc)
			connect_timeout = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--attach-timeout") && i + 1 < argc)
			attach_timeout = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--instance") && i + 1 < argc)
			instance = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--object-root") && i + 1 < argc)
			object_root = argv[++i];
		else if (!strcmp(argv[i], "--vm") && i + 1 < argc)
			vm_id = argv[++i];
		else {
			fprintf(stderr, "usage: vail-relay [--mount DIR] [--link PATH] [--port N] [--instance N] "
				"[--connect-timeout SEC] [--attach-timeout SEC] [--vm VM-GUID | --object-root WSL\\VM-GUID\\wslg]\n");
			return 2;
		}
	}
	if (port < 1024 || port > 65535 || instance < 0 || instance > 999 ||
	    connect_timeout < 1 || connect_timeout > 3600 || attach_timeout < 1 || attach_timeout > 3600)
		return 2;
	if (!object_root) {
		if (!vm_id)
			vm_id = getenv("WSL2_VM_ID");
		static char root[128];
		if (!vm_id || !*vm_id || snprintf(root, sizeof(root), "WSL\\%s\\wslg", vm_id) >= (int)sizeof(root)) {
			fprintf(stderr, "vail-relay: --object-root or WSL2_VM_ID is required\n");
			return 1;
		}
		object_root = root;
	}
	if (!link) {
		link = getenv("BERINGIA_VIEWER_SOCK");
		static char path[256];
		if ((!link || !*link) &&
		    bgr_link_socket_path(path, sizeof(path), instance, run_owner(instance), 0) < 0) {
			fprintf(stderr, "vail-relay: no viewer-link path for instance %d\n", instance);
			return 1;
		}
		if (!link || !*link)
			link = path;
	}
	char err[256];
	struct bgr_link_client *client = NULL;
	uint64_t connect_deadline = monotonic_ns() + (uint64_t)connect_timeout * 1000000000ull;
	while (!client && monotonic_ns() < connect_deadline) {
		client = bgr_link_client_connect(link, 1000, err, sizeof(err));
		if (!client)
			usleep(100000);
	}
	if (!client) {
		fprintf(stderr, "vail-relay: %s\n", err);
		return 1;
	}
	uint64_t attach_started = monotonic_ns();
	while (!bgr_link_client_attached(client)) {
		if (bgr_link_client_service(client) < 0 ||
		    monotonic_ns() - attach_started > (uint64_t)attach_timeout * 1000000000ull) {
			fprintf(stderr, "vail-relay: viewer link did not attach\n");
			bgr_link_client_close(client);
			return 1;
		}
		usleep(2000);
	}
	uint32_t width = 0, height = 0, stride = 0, format = 0;
	if (!bgr_link_client_geometry(client, &width, &height, &stride, &format) ||
	    width != VAIL_POOL_WIDTH || height != VAIL_POOL_HEIGHT || stride != VAIL_POOL_STRIDE ||
	    format != BGR_LINK_FMT_XRGB8888) {
		fprintf(stderr, "vail-relay: only 1920x1080 XRGB8888 is supported by this prototype\n");
		bgr_link_client_close(client);
		return 1;
	}
	char uuid[64];
	int uuid_fd = open("/proc/sys/kernel/random/uuid", O_RDONLY);
	if (uuid_fd < 0 || read(uuid_fd, uuid + 1, 36) != 36) {
		perror("vail-relay: read uuid");
		bgr_link_client_close(client);
		return 1;
	}
	close(uuid_fd);
	uuid[0] = '{';
	uuid[37] = '}';
	uuid[38] = '\0';
	char path[4096], object_path[512];
	if (snprintf(path, sizeof(path), "%s/%s", mount_path, uuid) >= (int)sizeof(path) ||
	    snprintf(object_path, sizeof(object_path), "%s\\%s", object_root, uuid) >= (int)sizeof(object_path)) {
		bgr_link_client_close(client);
		return 1;
	}
	const uint32_t slots = 2;
	size_t data_bytes = VAIL_POOL_GLOBAL_BYTES + slots * (size_t)VAIL_POOL_SLOT_BYTES;
	size_t pool_bytes = (data_bytes + 4095) & ~(size_t)4095;
	int fd = open(path, O_CREAT | O_EXCL | O_RDWR, S_IRUSR | S_IWUSR);
	if (fd < 0) {
		fprintf(stderr, "vail-relay: open %s: %s\n", path, strerror(errno));
		bgr_link_client_close(client);
		return 1;
	}
	if (fallocate(fd, 0, 0, (off_t)pool_bytes)) {
		fprintf(stderr, "vail-relay: fallocate: %s\n", strerror(errno));
		close(fd);
		bgr_link_client_close(client);
		return 1;
	}
	unsigned char *pool = mmap(NULL, pool_bytes, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (pool == MAP_FAILED) {
		fprintf(stderr, "vail-relay: mmap: %s\n", strerror(errno));
		close(fd);
		bgr_link_client_close(client);
		return 1;
	}
	memset(pool, 0, pool_bytes);
	struct vail_pool_global *global = (struct vail_pool_global *)pool;
	global->magic = VAIL_POOL_MAGIC;
	global->version = VAIL_POOL_VERSION;
	global->slots = slots;
	global->width = VAIL_POOL_WIDTH;
	global->height = VAIL_POOL_HEIGHT;
	global->stride = VAIL_POOL_STRIDE;
	global->slot_bytes = VAIL_POOL_SLOT_BYTES;
	global->payload_bytes = VAIL_POOL_PAYLOAD_BYTES;
	for (uint32_t i = 0; i < slots; i++) {
		struct vail_pool_slot_header *slot =
			(struct vail_pool_slot_header *)(pool + VAIL_POOL_GLOBAL_BYTES + i * (size_t)VAIL_POOL_SLOT_BYTES);
		slot->slot_index = i;
		slot->payload_words = VAIL_POOL_PAYLOAD_WORDS;
	}
	struct sigaction action = { 0 };
	action.sa_handler = on_signal;
	sigaction(SIGINT, &action, NULL);
	sigaction(SIGTERM, &action, NULL);
	signal(SIGPIPE, SIG_IGN);
	__atomic_store_n(&global->ready, 1, __ATOMIC_RELEASE);
	printf("VAIL_RELAY_READY path=%s slots=%u pool_bytes=%zu\n", object_path, slots, pool_bytes);
	fflush(stdout);
	int control = accept_control_vsock((uint32_t)port);
	if (control < 0) {
		munmap(pool, pool_bytes);
		close(fd);
		bgr_link_client_close(client);
		return 1;
	}
	uint64_t busy[2] = { 0, 0 };
	uint64_t published = 0, ack_ok = 0, ack_rejected = 0, stall_ns = 0, stall_started = 0;
	uint64_t first_publish = 0, last_publish = 0, copy_ns = 0, copy_max_ns = 0;
	uint64_t started = monotonic_ns(), last_report = started;
	uint32_t next_slot = 0;
	int result = 0, stopped = 0;
	while (!quit) {
		int free_slot = -1;
		for (uint32_t k = 0; k < slots; k++) {
			uint32_t i = (next_slot + k) % slots;
			if (!busy[i]) {
				free_slot = (int)i;
				break;
			}
		}
		if (free_slot >= 0) {
			if (stall_started) {
				stall_ns += monotonic_ns() - stall_started;
				stall_started = 0;
			}
			struct vail_pool_slot_header *slot = (struct vail_pool_slot_header *)(
				pool + VAIL_POOL_GLOBAL_BYTES + (size_t)free_slot * VAIL_POOL_SLOT_BYTES);
			uint32_t version = __atomic_load_n(&slot->seqlock, __ATOMIC_RELAXED);
			__atomic_store_n(&slot->seqlock, version + 1, __ATOMIC_RELEASE);
			struct bgr_link_frame_info info;
			uint64_t copy_started = monotonic_ns();
			int copied = bgr_link_client_frame(client, (uint8_t *)(slot + 1), VAIL_POOL_PAYLOAD_BYTES, &info);
			if (copied == 1) {
				slot->frame_seq = info.frame;
				slot->display_seq = info.seq;
				slot->display_vbl = info.vbl;
				slot->publish_monotonic_ns = info.publish_ns;
				slot->payload_words = VAIL_POOL_PAYLOAD_WORDS;
				__atomic_store_n(&slot->seqlock, version + 2, __ATOMIC_RELEASE);
				busy[free_slot] = info.frame;
				next_slot = ((uint32_t)free_slot + 1) % slots;
				__atomic_store_n(&global->latest_frame, info.frame, __ATOMIC_RELEASE);
				uint64_t publish_done = monotonic_ns();
				uint64_t elapsed_copy = publish_done - copy_started;
				copy_ns += elapsed_copy;
				if (elapsed_copy > copy_max_ns)
					copy_max_ns = elapsed_copy;
				if (!first_publish)
					first_publish = publish_done;
				last_publish = publish_done;
				published++;
				continue;
			}
			__atomic_store_n(&slot->seqlock, version, __ATOMIC_RELEASE);
			if (copied < 0) {
				fprintf(stderr, "vail-relay: unusable viewer-link pool\n");
				result = 1;
				break;
			}
		} else if (!stall_started) {
			stall_started = monotonic_ns();
		}
		struct pollfd pfd[2] = {
			{ .fd = control, .events = POLLIN },
			{ .fd = bgr_link_client_fd(client), .events = POLLIN },
		};
		int ready = poll(pfd, 2, 1);
		if (ready < 0 && errno == EINTR)
			continue;
		if (ready < 0) {
			result = 1;
			break;
		}
		if (pfd[1].revents && bgr_link_client_service(client) < 0) {
			fprintf(stderr, "vail-relay: viewer link closed\n");
			break;
		}
		if (pfd[0].revents) {
			struct vail_control_message message;
			if (socket_read_all(control, &message, sizeof(message))) {
				fprintf(stderr, "vail-relay: ACK channel closed\n");
				break;
			}
			if (message.type == VAIL_CONTROL_STOP) {
				stopped = 1;
				break;
			}
			if (message.type != VAIL_CONTROL_ACK) {
				fprintf(stderr, "vail-relay: unexpected control type %u\n", message.type);
				result = 1;
				break;
			}
			if (message.slot < slots && message.frame && busy[message.slot] == message.frame) {
				busy[message.slot] = 0;
				ack_ok++;
			} else {
				ack_rejected++;
			}
		}
		uint64_t now = monotonic_ns();
		if (now - last_report >= 10000000000ull) {
			printf("VAIL_RELAY_STATS published=%llu ack_ok=%llu ack_rejected=%llu busy=%llu,%llu\n",
			       (unsigned long long)published, (unsigned long long)ack_ok,
			       (unsigned long long)ack_rejected, (unsigned long long)busy[0],
			       (unsigned long long)busy[1]);
			fflush(stdout);
			last_report = now;
		}
	}
	if (stall_started)
		stall_ns += monotonic_ns() - stall_started;
	__atomic_store_n(&global->stop, 1, __ATOMIC_RELEASE);
	uint64_t relay_done = monotonic_ns();
	printf("VAIL_RELAY_DONE published=%llu ack_ok=%llu ack_rejected=%llu stall_ms=%.3f busy=%llu,%llu result=%d stop=%d\n",
	       (unsigned long long)published, (unsigned long long)ack_ok, (unsigned long long)ack_rejected,
	       stall_ns / 1e6, (unsigned long long)busy[0], (unsigned long long)busy[1], result, stopped);
	printf("VAIL_RELAY_ELAPSED %.3f s\n", (relay_done - started) / 1e9);
	double active_s = published > 1 ? (last_publish - first_publish) / 1e9 : 0;
	printf("VAIL_RELAY_LINUX_SPAN %.3f s (not a Windows-QPC rate); copy avg %.3f ms max %.3f ms\n",
	       active_s, published ? copy_ns / (double)published / 1e6 : 0, copy_max_ns / 1e6);
	printf("VAIL_RELAY_TIMING start=%llu first=%llu last=%llu done=%llu\n",
	       (unsigned long long)started, (unsigned long long)first_publish,
	       (unsigned long long)last_publish, (unsigned long long)relay_done);
	fflush(stdout);
	close(control);
	munmap(pool, pool_bytes);
	close(fd);
	bgr_link_client_close(client);
	return result;
}
