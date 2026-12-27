package io.github.yasinaz.ekip

import android.app.Application
import io.github.yasinaz.ekip.session.EkipSessionManager

class EkipApplication : Application() {

    lateinit var sessionManager: EkipSessionManager
        private set

    override fun onCreate() {
        super.onCreate()
        sessionManager = EkipSessionManager(this)
    }

    override fun onTerminate() {
        sessionManager.shutdown()
        super.onTerminate()
    }
}
