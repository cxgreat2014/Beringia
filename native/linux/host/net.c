// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia0: a virtual Ethernet link to the foreign kernel (its en0, native/macos/kexts/BeringiaNet).
 *
 * What Linux transmits on beringia0 is queued for the foreign kernel, which takes frames one at a time with a host call
 * (bh_net_recv); what the foreign kernel sends (bh_net_send) arrives on beringia0 as received frames. Linux does the
 * rest: an address on beringia0, DHCP and NAT (tools/net/beringia-net.sh). The design follows xnulinux's fki xnu0 link.
 * Instance N (docs/adr/0009-two-instances.md) has beringiaN.
 *
 * Both host calls run in the host-call context (interrupts and preemption off, no sleeping): GFP_ATOMIC allocations
 * and a spinlocked skb queue. netif_rx() must not run with interrupts off (it enables bottom halves, which may run the
 * network softirq on the spot), so bh_net_send turns them on around it, as xnulinux's fki does; the loader's block
 * calls do the same around file I/O. The queue is bounded; when it is full, Linux's frames are dropped and counted.
 */
#include <linux/etherdevice.h>
#include <linux/module.h>
#include <linux/netdevice.h>
#include <linux/skbuff.h>
#include "internal.h"

#define NET_QUEUE_MAX   512

static struct net_device *net_dev;
static struct sk_buff_head net_queue;      /* Linux -> foreign kernel */

static netdev_tx_t net_xmit(struct sk_buff *skb, struct net_device *dev)
{
	if (skb_queue_len(&net_queue) >= NET_QUEUE_MAX) {
		dev->stats.tx_dropped++;
		dev_kfree_skb_any(skb);
		return NETDEV_TX_OK;
	}
	dev->stats.tx_packets++;
	dev->stats.tx_bytes += skb->len;
	skb_orphan(skb);        /* queued until the foreign kernel polls: do not keep a Linux socket's memory charged */
	skb_queue_tail(&net_queue, skb);
	return NETDEV_TX_OK;
}

static int net_open(struct net_device *dev)
{
	netif_carrier_on(dev);
	netif_start_queue(dev);
	return 0;
}

static int net_stop(struct net_device *dev)
{
	netif_stop_queue(dev);
	skb_queue_purge(&net_queue);
	return 0;
}

static const struct net_device_ops net_ops = {
	.ndo_open = net_open,
	.ndo_stop = net_stop,
	.ndo_start_xmit = net_xmit,
	.ndo_set_mac_address = eth_mac_addr,
	.ndo_validate_addr = eth_validate_addr,
};

long bh_net_send(const void *frame, unsigned long len)
{
	struct net_device *dev = READ_ONCE(net_dev);
	struct sk_buff *skb;

	if (!dev)
		return -ENODEV;
	if (len < ETH_HLEN || len > ETH_FRAME_LEN)
		return -EINVAL;
	if (!netif_running(dev))
		return 0;               /* the link is down on the Linux side: the frame is lost, as on a wire */
	skb = netdev_alloc_skb(dev, len + NET_IP_ALIGN);
	if (!skb) {
		dev->stats.rx_dropped++;
		return -ENOMEM;
	}
	skb_reserve(skb, NET_IP_ALIGN);
	skb_put_data(skb, frame, len);
	skb->protocol = eth_type_trans(skb, dev);
	dev->stats.rx_packets++;
	dev->stats.rx_bytes += len;
	if (irqs_disabled()) {  /* the host-call context: netif_rx needs interrupts on (see the top of the file) */
		local_irq_enable();
		netif_rx(skb);
		local_irq_disable();
	} else {
		netif_rx(skb);
	}
	return 0;
}
EXPORT_SYMBOL(bh_net_send);

long bh_net_recv(void *buf, unsigned long size)
{
	struct sk_buff *skb = skb_dequeue(&net_queue);
	long len;

	if (!skb)
		return 0;
	len = skb->len;
	if (len > size || skb_copy_bits(skb, 0, buf, len)) {
		if (net_dev)
			net_dev->stats.tx_dropped++;
		dev_kfree_skb_any(skb);
		return -EMSGSIZE;
	}
	dev_consume_skb_any(skb);       /* delivered, not dropped */
	return len;
}
EXPORT_SYMBOL(bh_net_recv);

int bh_net_init(void)
{
	struct net_device *dev;
	int err;

	skb_queue_head_init(&net_queue);
	dev = alloc_etherdev(0);
	if (!dev)
		return -ENOMEM;
	strscpy(dev->name, "beringia" BH_STR(BERINGIA_INSTANCE), IFNAMSIZ);	/* beringia0, beringia1, ... */
	dev->netdev_ops = &net_ops;
	dev->max_mtu = ETH_DATA_LEN;
	eth_hw_addr_random(dev);
	netif_carrier_off(dev);
	err = register_netdev(dev);
	if (err) {
		free_netdev(dev);
		return err;
	}
	WRITE_ONCE(net_dev, dev);
	return 0;
}

void bh_net_exit(void)
{
	struct net_device *dev = net_dev;

	if (!dev)
		return;
	WRITE_ONCE(net_dev, NULL);
	unregister_netdev(dev);
	skb_queue_purge(&net_queue);
	free_netdev(dev);
}
