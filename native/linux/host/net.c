// SPDX-License-Identifier: GPL-2.0-only
/*
 * beringia<N>: per-instance virtual Ethernet link to the foreign kernel (en0, native/macos/kexts/BeringiaNet).
 */
#include <linux/etherdevice.h>
#include <linux/module.h>
#include <linux/netdevice.h>
#include <linux/skbuff.h>
#include "internal.h"

#define NET_QUEUE_MAX   512

struct bh_net {
	struct net_device *dev;
	struct sk_buff_head queue;	/* Linux -> foreign kernel */
};

static netdev_tx_t net_xmit(struct sk_buff *skb, struct net_device *dev)
{
	struct bh_net *n = netdev_priv(dev);

	if (skb_queue_len(&n->queue) >= NET_QUEUE_MAX) {
		dev->stats.tx_dropped++;
		dev_kfree_skb_any(skb);
		return NETDEV_TX_OK;
	}
	dev->stats.tx_packets++;
	dev->stats.tx_bytes += skb->len;
	skb_orphan(skb);
	skb_queue_tail(&n->queue, skb);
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
	struct bh_net *n = netdev_priv(dev);

	netif_stop_queue(dev);
	skb_queue_purge(&n->queue);
	return 0;
}

static const struct net_device_ops net_ops = {
	.ndo_open = net_open,
	.ndo_stop = net_stop,
	.ndo_start_xmit = net_xmit,
	.ndo_set_mac_address = eth_mac_addr,
	.ndo_validate_addr = eth_validate_addr,
};

long bh_net_send(struct bh_instance *inst, const void *frame, unsigned long len)
{
	struct bh_net *n = inst ? READ_ONCE(inst->net) : NULL;
	struct net_device *dev = n ? READ_ONCE(n->dev) : NULL;
	struct sk_buff *skb;

	if (!dev)
		return -ENODEV;
	if (len < ETH_HLEN || len > ETH_FRAME_LEN)
		return -EINVAL;
	if (!netif_running(dev))
		return 0;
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
	if (irqs_disabled()) {
		local_irq_enable();
		netif_rx(skb);
		local_irq_disable();
	} else {
		netif_rx(skb);
	}
	return 0;
}
EXPORT_SYMBOL(bh_net_send);

long bh_net_recv(struct bh_instance *inst, void *buf, unsigned long size)
{
	struct bh_net *n = inst ? READ_ONCE(inst->net) : NULL;
	struct sk_buff *skb;
	long len;

	if (!n)
		return 0;
	skb = skb_dequeue(&n->queue);
	if (!skb)
		return 0;
	len = skb->len;
	if (len > size || skb_copy_bits(skb, 0, buf, len)) {
		if (n->dev)
			n->dev->stats.tx_dropped++;
		dev_kfree_skb_any(skb);
		return -EMSGSIZE;
	}
	dev_consume_skb_any(skb);
	return len;
}
EXPORT_SYMBOL(bh_net_recv);

int bh_net_init(struct bh_instance *inst)
{
	struct net_device *dev;
	struct bh_net *n;
	int err;

	if (!inst)
		return -EINVAL;
	dev = alloc_etherdev(sizeof(*n));
	if (!dev)
		return -ENOMEM;
	n = netdev_priv(dev);
	n->dev = dev;
	skb_queue_head_init(&n->queue);
	snprintf(dev->name, IFNAMSIZ, "beringia%u", inst->id);
	dev->netdev_ops = &net_ops;
	dev->max_mtu = ETH_DATA_LEN;
	eth_hw_addr_random(dev);
	netif_carrier_off(dev);
	err = register_netdev(dev);
	if (err) {
		free_netdev(dev);
		return err;
	}
	WRITE_ONCE(inst->net, n);
	return 0;
}

void bh_net_exit(struct bh_instance *inst)
{
	struct bh_net *n = inst ? inst->net : NULL;
	struct net_device *dev;

	if (!n)
		return;
	dev = n->dev;
	WRITE_ONCE(inst->net, NULL);
	WRITE_ONCE(n->dev, NULL);
	unregister_netdev(dev);
	skb_queue_purge(&n->queue);
	free_netdev(dev);
}

void bh_net_free(struct bh_instance *inst)
{
	/* Freed in bh_net_exit once unregister_netdev completes. */
}
