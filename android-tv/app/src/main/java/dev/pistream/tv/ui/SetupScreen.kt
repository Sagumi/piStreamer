package dev.pistream.tv.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.tv.material3.MaterialTheme
import androidx.tv.material3.Text
import dev.pistream.tv.Api
import dev.pistream.tv.AppModel
import dev.pistream.tv.Nav
import dev.pistream.tv.Screen
import kotlinx.coroutines.launch

/**
 * A text box that works with the remote. The remote lands on a frame around the text field, so
 * the TV keyboard doesn't pop up just from moving through a form; OK starts typing, and Up/Down
 * or Back leave the field.
 */
@Composable
fun Field(
    label: String,
    value: String,
    onChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    placeholder: String = "",
    password: Boolean = false,
    keyboard: KeyboardType = KeyboardType.Text,
    imeAction: ImeAction = ImeAction.Done,
    onIme: () -> Unit = {},
) {
    var editing by remember { mutableStateOf(false) }
    var frameFocused by remember { mutableStateOf(false) }
    var textFocused by remember { mutableStateOf(false) }
    val frameFocus = remember { FocusRequester() }
    val textFocus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    val keyboardController = LocalSoftwareKeyboardController.current
    val shape = RoundedCornerShape(8.dp)

    fun stopEditing() {
        editing = false
        runCatching { frameFocus.requestFocus() }
    }

    LaunchedEffect(editing) {
        if (editing) {
            runCatching { textFocus.requestFocus() }
            keyboardController?.show()
        }
    }

    Column(modifier) {
        Text(label, color = Pi.muted, style = MaterialTheme.typography.bodySmall)
        Spacer(Modifier.height(6.dp))
        Box(
            Modifier.fillMaxWidth()
                .focusRequester(frameFocus)
                .onFocusChanged { frameFocused = it.isFocused }
                .onKeyEvent { e ->
                    val ok = e.key == Key.DirectionCenter || e.key == Key.Enter || e.key == Key.NumPadEnter
                    if (ok && frameFocused && e.type == KeyEventType.KeyUp) { editing = true; true } else false
                }
                .focusable()
                .background(Pi.panel2, shape)
                .border(2.dp, if (frameFocused || textFocused) Pi.accent else Color.Transparent, shape)
                .padding(horizontal = 14.dp, vertical = 12.dp),
        ) {
            BasicTextField(
                value = value,
                onValueChange = onChange,
                singleLine = true,
                textStyle = TextStyle(color = Pi.text, fontSize = 18.sp),
                cursorBrush = SolidColor(Pi.accent),
                visualTransformation = if (password) PasswordVisualTransformation() else VisualTransformation.None,
                keyboardOptions = KeyboardOptions(keyboardType = if (password) KeyboardType.Password else keyboard, imeAction = imeAction),
                keyboardActions = KeyboardActions(onAny = {
                    onIme()
                    if (textFocused) stopEditing() // onIme didn't move focus on: back to the frame
                }),
                modifier = Modifier.fillMaxWidth()
                    .focusRequester(textFocus)
                    .focusProperties { canFocus = editing }
                    .onFocusChanged {
                        textFocused = it.isFocused
                        if (!it.isFocused) editing = false
                    }
                    // The text field keeps D-pad Up/Down for its cursor: use them to leave it.
                    .onPreviewKeyEvent { e ->
                        if (e.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                        when (e.key) {
                            Key.DirectionDown -> { focusManager.moveFocus(FocusDirection.Down); true }
                            Key.DirectionUp -> { focusManager.moveFocus(FocusDirection.Up); true }
                            Key.Back -> { stopEditing(); true }
                            else -> false
                        }
                    },
                decorationBox = { inner ->
                    Box {
                        if (value.isEmpty()) Text(placeholder, color = Pi.muted, fontSize = 18.sp)
                        inner()
                    }
                },
            )
        }
    }
}

@Composable
fun SetupScreen(app: AppModel, nav: Nav, mem: ScreenMemory) {
    val scope = rememberCoroutineScope()
    var server by remember { mutableStateOf(app.prefs.server) }
    var user by remember { mutableStateOf(app.prefs.user) }
    var password by remember { mutableStateOf(app.prefs.password) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val first = remember { FocusRequester() }
    val userFocus = remember { FocusRequester() }
    val passFocus = remember { FocusRequester() }
    val connectFocus = remember { FocusRequester() }

    fun connect() {
        if (busy) return
        val url = Api.normalize(server)
        if (url.isEmpty()) { error = "Type your server's address, like 192.168.1.20:8096"; return }
        busy = true
        error = null
        scope.launch {
            try {
                Api(url, user.trim(), password).status()
                app.connect(url, user.trim(), password)
                nav.reset(Screen.Main)
            } catch (e: Exception) {
                error = (e.message ?: "Couldn't connect") + "\n($url)"
            } finally {
                busy = false
            }
        }
    }

    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        // Scrolls when the keyboard takes the bottom of the screen, keeping the field in view.
        Column(Modifier.width(560.dp).verticalScroll(rememberScrollState()).padding(vertical = 24.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Logo(44.dp)
                Spacer(Modifier.width(14.dp))
                Text("PiStream", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold)
            }
            Spacer(Modifier.height(10.dp))
            Text("Connect to your PiStream server.", color = Pi.muted)
            Spacer(Modifier.height(24.dp))
            Field("Server address", server, { server = it }, Modifier.focusRequester(first),
                placeholder = "192.168.1.20:8096", keyboard = KeyboardType.Uri, imeAction = ImeAction.Next,
                onIme = { runCatching { userFocus.requestFocus() } })
            Spacer(Modifier.height(14.dp))
            Field("Username (only if the server asks for one)", user, { user = it }, Modifier.focusRequester(userFocus),
                imeAction = ImeAction.Next, onIme = { runCatching { passFocus.requestFocus() } })
            Spacer(Modifier.height(14.dp))
            Field("Password", password, { password = it }, Modifier.focusRequester(passFocus), password = true,
                onIme = { runCatching { connectFocus.requestFocus() }; connect() })
            Spacer(Modifier.height(22.dp))
            PrimaryButton(if (busy) "Connecting…" else "Connect", Modifier.focusRequester(connectFocus)) { connect() }
            error?.let {
                Spacer(Modifier.height(14.dp))
                Text(it, color = Color(0xFFFF8A80))
            }
        }
    }
    LaunchedEffect(Unit) { runCatching { first.requestFocus() } }
}
