# deploy

An example for Kubernetes, with Kustomize. It starts the core and the ping plugin in the
namespace `hera`. It is an example and no finished installation: copy it into a repository of
your own. The design is [`docs/designs/deployment.md`](../docs/designs/deployment.md), and the
runbook for the first start is
[`docs/runbooks/e2ee-first-run.md`](../docs/runbooks/e2ee-first-run.md).

## Files

- `kustomization.yaml`: the list of the files, the namespace and the two image versions.
- `namespace.yaml`: the namespace `hera`.
- `hera.yaml`: the Deployment of the core, the Service on port 7878 and the claim for the
  volume at `/data`.
- `ping.yaml`: the Deployment of the ping plugin.
- `networkpolicy.yaml`: only pods with the label `hera.plugin: "true"` reach the core.
- `secret.example.yaml`: the keys of the Secret `hera`, with placeholder values. The
  kustomization does not list it.

## What to change

1. Make the Secret `hera` in the namespace `hera`, with the secret tool of your cluster. The
   pods do not start without it.
2. In `hera.yaml`: the URL of the homeserver, the user id of the bot, the rooms and the
   admins.
3. In `hera.yaml`: a storage class for the claim, if the cluster has no default.
4. In `kustomization.yaml`: the image versions.

Then render and apply:

```bash
kubectl kustomize deploy/
kubectl apply -k deploy/
```

## What the example does not decide

- The storage class and the size of the volume.
- The secret tool.
- The nodes for the pods.
- Egress. The NetworkPolicy limits ingress only. If you limit egress, allow DNS and the
  homeserver for the core, and DNS and the core for each plugin.

## What to know

- The NetworkPolicy needs a network plugin that enforces it. Without one, each pod of the
  cluster reaches the plugin port.
- The kubelet probes the core from the node. Most network plugins let that traffic pass a
  NetworkPolicy. Check it for your plugin: if the probes fail, the core starts again and
  again.
- Each probe gives two lines at the level `info` in the log of the core: `plugin connected`
  and `plugin disconnected`.
- The core logs a warning at each start because it listens on `0.0.0.0`. In a pod that
  address is correct. The NetworkPolicy decides who reaches the port.
- The ping plugin exits when the core does not listen yet. Its pod starts again until the
  core is up. That is normal at the first start.
- Run one replica of the core. Two copies must never share the account or the volume.
- A new plugin is a Deployment like `ping.yaml`: the label `hera.plugin: "true"`, the
  variable `HERA_CORE_ADDR` and only the key `HERA_PLUGIN_TOKEN` of the Secret.
