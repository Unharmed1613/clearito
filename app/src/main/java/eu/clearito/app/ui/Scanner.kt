package eu.clearito.app.ui

import android.Manifest.permission.CAMERA
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.net.Uri
import android.provider.Settings
import android.util.Size
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.core.resolutionselector.ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.lifecycle.awaitInstance
import androidx.camera.view.PreviewView
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat.checkSelfPermission
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import eu.clearito.app.R
import eu.clearito.app.data.readQrCode
import java.util.concurrent.Executors
import kotlinx.coroutines.awaitCancellation
import uniffi.clearito_ffi.KernException

@Composable
fun Scanner(form: Form, back: () -> Unit) {
    val context = LocalContext.current
    var allowed by remember { mutableStateOf(context.has(CAMERA)) }
    var refused by remember { mutableStateOf(false) }
    // It may have been allowed in the settings meanwhile.
    LifecycleResumeEffect(Unit) {
        allowed = context.has(CAMERA)
        onPauseOrDispose {}
    }
    val launcher = rememberLauncherForActivityResult(RequestPermission()) {
        allowed = it
        refused = !it
    }
    LaunchedEffect(Unit) { if (!allowed) launcher.launch(CAMERA) }

    Page(
        stringResource(R.string.scan),
        back,
        { if (refused && !allowed) MainButton(stringResource(R.string.app_settings)) { context.openAppSettings() } },
    ) {
        if (allowed) {
            // The same wrong code is seen many times a second.
            var wrong by remember { mutableStateOf<String?>(null) }
            Body(stringResource(R.string.scan_text))
            Camera { text ->
                if (text == wrong) return@Camera
                form.run {
                    try {
                        connect(form, text)
                        wrong = text
                    } catch (e: KernException) {
                        wrong = text
                        throw e
                    }
                }
            }
            ProblemText(form.problem)
        } else if (refused) {
            Body(stringResource(R.string.camera_refused))
        }
    }
}

/** Shows what the camera sees. The pictures never leave the memory. */
@Composable
private fun Camera(onText: (String) -> Unit) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val description = stringResource(R.string.camera)
    val found by rememberUpdatedState(onText)
    var missing by remember { mutableStateOf(false) }
    val view = remember { PreviewView(context).apply { implementationMode = PreviewView.ImplementationMode.COMPATIBLE } }
    if (missing) {
        Body(stringResource(R.string.no_camera))
        return
    }
    AndroidView(
        { view },
        Modifier
            .fillMaxWidth()
            .aspectRatio(1f)
            .clip(RoundedCornerShape(16.dp))
            .semantics { contentDescription = description },
    )
    LaunchedEffect(owner) {
        val provider = ProcessCameraProvider.awaitInstance(context)
        val selector = listOf(CameraSelector.DEFAULT_BACK_CAMERA, CameraSelector.DEFAULT_FRONT_CAMERA)
            .find { provider.hasCamera(it) }
        if (selector == null) {
            missing = true
            return@LaunchedEffect
        }
        val size = ResolutionStrategy(Size(1280, 720), FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER)
        val analysis = ImageAnalysis.Builder()
            .setResolutionSelector(ResolutionSelector.Builder().setResolutionStrategy(size).build())
            .build()
        val thread = Executors.newSingleThreadExecutor()
        analysis.setAnalyzer(thread) { image ->
            val text = image.use(::readQrCode)
            if (text != null) view.post { found(text) }
        }
        val preview = Preview.Builder().build().apply { surfaceProvider = view.surfaceProvider }
        try {
            provider.bindToLifecycle(owner, selector, preview, analysis)
            awaitCancellation()
        } finally {
            provider.unbind(preview, analysis)
            thread.shutdown()
        }
    }
}

/** Only the brightness, which is the first plane. */
private fun readQrCode(image: ImageProxy): String? {
    val plane = image.planes[0]
    val pixels = ByteArray(plane.rowStride * image.height)
    plane.buffer.get(pixels, 0, minOf(pixels.size, plane.buffer.remaining()))
    return readQrCode(pixels, plane.rowStride, image.width, image.height)
}

fun Context.has(permission: String) = checkSelfPermission(this, permission) == PERMISSION_GRANTED

fun Context.openAppSettings() =
    startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
