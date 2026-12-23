package eu.clearito.app

import android.annotation.SuppressLint
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.work.ExistingWorkPolicy.REPLACE
import androidx.work.OneTimeWorkRequest
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import androidx.work.workDataOf
import eu.clearito.app.data.reminderTimes
import eu.clearito.app.ui.formatDay
import java.time.ZoneId
import java.util.concurrent.TimeUnit.MILLISECONDS

private const val DELETION = "deletion"
private const val CHANNEL = "account"
private const val NOTIFICATION = 1
private val NAMES = listOf("reminder_first", "reminder_last")

/** Reminds the user to open the app before the server deletes the unused account. */
class Reminder(context: Context, parameters: WorkerParameters) : Worker(context, parameters) {
    // Without the permission Android just does not show it.
    @SuppressLint("MissingPermission")
    override fun doWork(): Result {
        val context = applicationContext
        val day = context.formatDay(inputData.getLong(DELETION, 0))
        val channel = NotificationChannel(
            CHANNEL,
            context.getString(R.string.reminder_channel),
            NotificationManager.IMPORTANCE_DEFAULT,
        )
        val open = PendingIntent.getActivity(
            context,
            0,
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val text = context.getString(R.string.reminder_text, day)
        val notification = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(context.getString(R.string.app_name))
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        with(NotificationManagerCompat.from(context)) {
            createNotificationChannel(channel)
            notify(NOTIFICATION, notification)
        }
        return Result.success()
    }
}

/** Replaces earlier reminders. */
fun setReminders(context: Context, deletion: Long) {
    NotificationManagerCompat.from(context).cancel(NOTIFICATION)
    for ((name, time) in NAMES.zip(reminderTimes(deletion, ZoneId.systemDefault()))) {
        val delay = time * 1000 - System.currentTimeMillis()
        val work = OneTimeWorkRequest.Builder(Reminder::class.java)
            .setInitialDelay(delay.coerceAtLeast(0), MILLISECONDS)
            .setInputData(workDataOf(DELETION to deletion))
            .build()
        WorkManager.getInstance(context).enqueueUniqueWork(name, REPLACE, work)
    }
}

fun cancelReminders(context: Context) {
    NotificationManagerCompat.from(context).cancel(NOTIFICATION)
    for (name in NAMES) WorkManager.getInstance(context).cancelUniqueWork(name)
}
