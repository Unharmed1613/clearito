package eu.clearito.app.data

import uniffi.clearito_ffi.CoreInterface
import uniffi.clearito_ffi.Failure
import uniffi.clearito_ffi.KernException
import uniffi.clearito_ffi.Task

/** An envelope that waits on the server. */
class Packet(val id: String, val envelope: ByteArray)

/** What the server knows about a contact. */
class Found(val record: ByteArray, val envelopeKey: ByteArray, val keyPackage: ByteArray?)

/** What a run needs from the server. Every function throws like [exchange]. */
interface Server {
    /** The oldest ones. */
    fun waiting(): List<Packet>
    fun remove(packet: String)
    fun publish(address: Task.PublishAddress)
    fun takePackage(account: String): Found
    fun address(account: String): Found
    fun deliver(delivery: Task.Deliver)
}

private const val DAY = 24 * 60 * 60L
private const val MAX_TASKS = 50
private const val MAX_FETCHES = 20

/**
 * Receives what is waiting and does what the core wants to have done. Ends with an exception if the
 * server cannot be reached or is in trouble. The next run goes on from there.
 */
fun sync(core: CoreInterface, server: Server, now: () -> Long) {
    receive(core, server, now)
    core.releaseTasks()
    repeat(MAX_TASKS) {
        val task = core.nextTask(now()) ?: return
        work(core, server, task, now)
    }
}

private fun receive(core: CoreInterface, server: Server, now: () -> Long) {
    repeat(MAX_FETCHES) {
        val packets = server.waiting()
        if (packets.isEmpty()) return
        for (packet in packets) {
            try {
                core.receive(packet.envelope, now())
            } catch (_: KernException.Temporary) {
                // Those after it may need this one, so they wait too.
                return
            } catch (_: KernException) {
                // It will never be readable.
            }
            server.remove(packet.id)
        }
    }
}

private fun work(core: CoreInterface, server: Server, task: Task, now: () -> Long) {
    when (task) {
        is Task.PublishAddress -> {
            server.publish(task)
            core.addressPublished(task.deliveryHash, now())
        }
        is Task.TakePackage -> lookUp(core, task.account, now) {
            val found = server.takePackage(task.account)
            core.packageTaken(task.account, found.record, found.envelopeKey, checkNotNull(found.keyPackage), now())
        }
        is Task.FetchAddress -> lookUp(core, task.account, now) {
            val found = server.address(task.account)
            core.addressFetched(task.account, found.record, found.envelopeKey, now())
        }
        is Task.Deliver -> {
            try {
                server.deliver(task)
            } catch (e: ApiException) {
                core.deliveryFailed(task.id, failureOf(e) ?: throw e, now())
                return
            }
            core.delivered(task.id, now())
        }
    }
}

private fun lookUp(core: CoreInterface, account: String, now: () -> Long, work: () -> Unit) {
    val why = try {
        return work()
    } catch (e: ApiException) {
        failureOf(e) ?: throw e
    } catch (_: KernException.Failed) {
        // The server sent something wrong about this contact. The others should not have to wait.
        Failure.TooMany(DAY)
    }
    core.lookupFailed(account, why, now())
}

/** What a refusal means for one contact. Null if it says nothing about them. */
fun failureOf(e: ApiException): Failure? = when {
    e.ownAccount -> null
    e.code == "delivery_key_invalid" -> Failure.DeliveryKeyInvalid
    e.code == "unreachable" -> Failure.Unreachable
    e.code == "deleted" -> Failure.Deleted
    e.code == "too_many" || e.code == "too_many_requests" -> Failure.TooMany(e.retryAfter ?: 3600)
    e.code == "internal" || e.code == "session_invalid" -> null
    // It would be refused again, and nothing else would get its turn.
    else -> Failure.TooMany(DAY)
}
