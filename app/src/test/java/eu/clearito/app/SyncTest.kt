package eu.clearito.app

import eu.clearito.app.data.ApiException
import eu.clearito.app.data.Found
import eu.clearito.app.data.Packet
import eu.clearito.app.data.Server
import eu.clearito.app.data.failureOf
import eu.clearito.app.data.sync
import java.io.IOException
import java.lang.reflect.Proxy
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import uniffi.clearito_ffi.CoreInterface
import uniffi.clearito_ffi.Event
import uniffi.clearito_ffi.Failure
import uniffi.clearito_ffi.KernException
import uniffi.clearito_ffi.Task

/** Writes down what core and server are asked, in order. */
private class World(vararg tasks: Task, packets: List<String> = emptyList()) : Server {
    val log = mutableListOf<String>()
    val waiting = packets.toMutableList()
    val open = tasks.toMutableList()
    var receive: (String) -> Unit = {}
    var taken: (String) -> Unit = {}
    var refuse: (String) -> Unit = {}

    val core = object : CoreInterface by unused {
        override fun receive(envelope: ByteArray, now: Long): List<Event> {
            val id = envelope.decodeToString()
            receive.invoke(id)
            log += "stored $id"
            return emptyList()
        }

        override fun releaseTasks() {
            log += "release"
        }

        override fun nextTask(now: Long): Task? = open.removeFirstOrNull()

        override fun addressPublished(deliveryHash: ByteArray, now: Long) {
            log += "published"
        }

        override fun packageTaken(account: String, record: ByteArray, envelopeKey: ByteArray, `package`: ByteArray, now: Long) {
            taken(account)
            log += "package of $account"
        }

        override fun addressFetched(account: String, record: ByteArray, envelopeKey: ByteArray, now: Long) {
            log += "address of $account"
        }

        override fun lookupFailed(account: String, why: Failure, now: Long) {
            log += "no $account: ${name(why)}"
        }

        override fun delivered(id: Long, now: Long) {
            log += "delivered $id"
        }

        override fun deliveryFailed(id: Long, why: Failure, now: Long) {
            log += "failed $id: ${name(why)}"
        }
    }

    private fun name(why: Failure) = if (why is Failure.TooMany) "wait ${why.retryAfter}" else why::class.simpleName

    override fun waiting(): List<Packet> {
        refuse("waiting")
        return waiting.map { Packet(it, it.encodeToByteArray()) }
    }

    override fun remove(packet: String) {
        refuse("remove")
        waiting.remove(packet)
        log += "removed $packet"
    }

    override fun publish(address: Task.PublishAddress) = refuse("publish")

    override fun takePackage(account: String): Found {
        refuse(account)
        return Found(ByteArray(0), ByteArray(0), ByteArray(0))
    }

    override fun address(account: String): Found {
        refuse(account)
        return Found(ByteArray(0), ByteArray(0), null)
    }

    override fun deliver(delivery: Task.Deliver) = refuse("${delivery.id}")

    fun run() = sync(core, this) { 1000 }

    companion object {
        private val unused = Proxy.newProxyInstance(World::class.java.classLoader, arrayOf(CoreInterface::class.java)) { _, method, _ ->
            error("unexpected ${method.name}")
        } as CoreInterface
    }
}

private fun delivery(id: Long) = Task.Deliver(id, "device", null, ByteArray(0))

class SyncTest {
    @Test
    fun `packet is deleted after it was stored`() {
        val world = World(packets = listOf("a", "b"))
        world.run()
        assertEquals(listOf("stored a", "removed a", "stored b", "removed b", "release"), world.log)
    }

    @Test
    fun `temporary error keeps the packet and those after it`() {
        val world = World(delivery(1), packets = listOf("a", "b", "c"))
        world.receive = { if (it == "b") throw KernException.Temporary("disk full") }
        world.run()
        assertEquals(listOf("b", "c"), world.waiting)
        assertEquals(listOf("stored a", "removed a", "release", "delivered 1"), world.log)
    }

    @Test
    fun `unreadable packet is deleted`() {
        val world = World(packets = listOf("a", "b"))
        world.receive = { if (it == "a") throw KernException.Failed("unreadable") }
        world.run()
        assertEquals(listOf("removed a", "stored b", "removed b", "release"), world.log)
    }

    @Test
    fun `offline stops the run`() {
        val world = World(delivery(1), delivery(2), packets = listOf("a"))
        world.refuse = { if (it == "1") throw IOException() }
        assertThrows(IOException::class.java) { world.run() }
        assertEquals(listOf("stored a", "removed a", "release"), world.log)
        assertEquals(1, world.open.size)

        // The same goes for a server in trouble.
        val broken = World(delivery(1), delivery(2))
        broken.refuse = { if (it == "1") throw ApiException("internal") }
        assertThrows(ApiException::class.java) { broken.run() }
        assertEquals(1, broken.open.size)
    }

    @Test
    fun `every task is reported`() {
        val publish = Task.PublishAddress(ByteArray(0), ByteArray(0), true)
        val world = World(publish, Task.TakePackage("ada"), Task.FetchAddress("ben"), delivery(1))
        world.run()
        assertEquals(listOf("release", "published", "package of ada", "address of ben", "delivered 1"), world.log)
    }

    @Test
    fun `refused tasks are reported and the run goes on`() {
        val world = World(delivery(1), Task.TakePackage("ada"), Task.FetchAddress("ben"), delivery(2))
        world.refuse = {
            when (it) {
                "1" -> throw ApiException("delivery_key_invalid")
                "ada" -> throw ApiException("deleted")
                "ben" -> throw ApiException("unreachable")
            }
        }
        world.run()
        val expected = listOf("release", "failed 1: DeliveryKeyInvalid", "no ada: Deleted", "no ben: Unreachable", "delivered 2")
        assertEquals(expected, world.log)
    }

    @Test
    fun `an invalid answer about one contact does not stop the others`() {
        val world = World(Task.TakePackage("ada"), delivery(1))
        world.taken = { throw KernException.Failed("not signed") }
        world.run()
        assertEquals(listOf("release", "no ada: wait 86400", "delivered 1"), world.log)
    }

    @Test
    fun `every error has a meaning`() {
        val why = { code: String -> failureOf(ApiException(code, retryAfter = 60)) }
        assertEquals(Failure.DeliveryKeyInvalid, why("delivery_key_invalid"))
        assertEquals(Failure.Unreachable, why("unreachable"))
        assertEquals(Failure.Deleted, why("deleted"))
        assertEquals(Failure.TooMany(60), why("too_many_requests"))
        assertEquals(Failure.TooMany(3600), failureOf(ApiException("too_many")))
        assertEquals(Failure.TooMany(86400), failureOf(ApiException("bad_request")))
        for (code in listOf("internal", "session_invalid")) assertEquals(code, null, why(code))
        // This is about the own account, not about the contact.
        assertEquals(null, failureOf(ApiException("deleted", ownAccount = true)))
    }

    @Test
    fun `fifty tasks at most`() {
        val world = World(*Array(60) { delivery(it.toLong()) })
        world.run()
        assertEquals(10, world.open.size)
    }
}
