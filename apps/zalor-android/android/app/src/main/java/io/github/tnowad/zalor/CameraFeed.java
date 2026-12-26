package io.github.tnowad.zalor;

import android.Manifest;
import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.graphics.ImageFormat;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.util.Size;
import android.view.Surface;

import java.nio.ByteBuffer;
import java.util.Collections;

/**
 * The camera of one call, through Camera2. It is closed while the activity is paused. Everything
 * but {@link #start} and {@link #stop} happens on the camera's own thread.
 */
@SuppressWarnings("deprecation") // the capture session from a list of surfaces, for Android 8
final class CameraFeed implements Application.ActivityLifecycleCallbacks {
    private static final int WIDTH = 640;
    private static final int HEIGHT = 480;

    private static native void nativeFrame(long session, ByteBuffer y, int yStride, ByteBuffer u,
            ByteBuffer v, int uvStride, int uvStep, int width, int height, int sensor,
            int display, boolean front);

    private static native void nativeError(long session, String message);

    final long session;
    private final Activity activity;
    private final CameraManager manager;
    private final HandlerThread thread = new HandlerThread("zalor-camera");
    private Handler handler;
    private boolean front;
    private boolean paused;
    private boolean stopped;
    /** The light, asked for by a scan; it goes on again when the camera reopens. */
    private boolean torch;
    /** Whether the camera now open has a light. Read from Rust's thread. */
    private volatile boolean flash;
    private CameraDevice device;
    private CameraCaptureSession streaming;
    private CaptureRequest.Builder streamRequest;
    private ImageReader reader;
    /** Grows at each open and close, so that late answers of an earlier one are dropped. */
    private int generation;

    CameraFeed(Activity activity, long session, boolean front) {
        this.activity = activity;
        this.session = session;
        this.front = front;
        manager = (CameraManager) activity.getSystemService(Context.CAMERA_SERVICE);
    }

    static int facings(Activity activity) {
        CameraManager manager =
                (CameraManager) activity.getSystemService(Context.CAMERA_SERVICE);
        int found = 0;
        try {
            for (String id : manager.getCameraIdList()) {
                Integer facing = manager.getCameraCharacteristics(id)
                        .get(CameraCharacteristics.LENS_FACING);
                if (facing != null && facing == CameraCharacteristics.LENS_FACING_FRONT) {
                    found |= 1;
                } else if (facing != null && facing == CameraCharacteristics.LENS_FACING_BACK) {
                    found |= 2;
                }
            }
        } catch (CameraAccessException e) {
            return 0;
        }
        return found;
    }

    void start() {
        thread.start();
        handler = new Handler(thread.getLooper());
        activity.getApplication().registerActivityLifecycleCallbacks(this);
        // Started while the app is paused: wait for the resume. Asked on the main thread, where
        // the callbacks above run, so that a resume cannot slip in between.
        new Handler(Looper.getMainLooper()).post(() -> {
            Notify notify = Notify.get();
            if (notify != null && !notify.resumed()) {
                handler.post(() -> paused = true);
            }
        });
        Permissions.request(activity, Manifest.permission.CAMERA, granted -> {
            if (granted) {
                handler.post(this::open);
            } else {
                // zalor_backend::platform_media::CAMERA_DENIED: the app says it.
                handler.post(() -> fail("camera permission denied"));
            }
        });
    }

    void stop() {
        activity.getApplication().unregisterActivityLifecycleCallbacks(this);
        handler.post(() -> {
            stopped = true;
            close();
        });
        thread.quitSafely();
        try {
            thread.join(2000);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    boolean hasTorch() {
        return flash;
    }

    void torch(boolean on) {
        handler.post(() -> {
            torch = on;
            repeat();
        });
    }

    /** Sends the repeating request again, with the light as it should be now. */
    private void repeat() {
        if (streaming == null || streamRequest == null) {
            return;
        }
        streamRequest.set(CaptureRequest.FLASH_MODE, torch && flash
                ? CaptureRequest.FLASH_MODE_TORCH
                : CaptureRequest.FLASH_MODE_OFF);
        try {
            streaming.setRepeatingRequest(streamRequest.build(), null, handler);
        } catch (CameraAccessException | IllegalStateException e) {
            fail("the camera stopped: " + e.getMessage());
        }
    }

    void flip() {
        handler.post(() -> {
            front = !front;
            close();
            open();
        });
    }

    private void fail(String message) {
        if (!stopped) {
            nativeError(session, message);
        }
    }

    private void open() {
        if (stopped || paused || device != null
                || !Permissions.granted(activity, Manifest.permission.CAMERA)) {
            return;
        }
        close(); // one opening still under way
        final int opening = generation;
        try {
            String id = pick();
            if (id == null) {
                fail("cannot open the camera: there is none");
                return;
            }
            CameraCharacteristics about = manager.getCameraCharacteristics(id);
            Integer mounted = about.get(CameraCharacteristics.SENSOR_ORIENTATION);
            Integer facing = about.get(CameraCharacteristics.LENS_FACING);
            final int sensor = mounted == null ? 0 : mounted;
            final boolean faces = facing != null
                    && facing == CameraCharacteristics.LENS_FACING_FRONT;
            flash = Boolean.TRUE.equals(
                    about.get(CameraCharacteristics.FLASH_INFO_AVAILABLE));
            Size size = size(about);
            reader = ImageReader.newInstance(
                    size.getWidth(), size.getHeight(), ImageFormat.YUV_420_888, 3);
            reader.setOnImageAvailableListener(r -> deliver(r, sensor, faces), handler);
            final ImageReader into = reader;
            manager.openCamera(id, new CameraDevice.StateCallback() {
                @Override
                public void onOpened(CameraDevice camera) {
                    if (opening != generation) {
                        camera.close();
                        return;
                    }
                    device = camera;
                    stream(camera, into, opening);
                }

                @Override
                public void onDisconnected(CameraDevice camera) {
                    camera.close();
                    if (opening == generation) {
                        close();
                        fail("another app took the camera");
                    }
                }

                @Override
                public void onError(CameraDevice camera, int error) {
                    camera.close();
                    if (opening == generation) {
                        close();
                        fail("cannot open the camera: error " + error);
                    }
                }
            }, handler);
        } catch (CameraAccessException | SecurityException | IllegalArgumentException e) {
            fail("cannot open the camera: " + e.getMessage());
        }
    }

    private void stream(CameraDevice camera, ImageReader into, int opening) {
        try {
            CaptureRequest.Builder request =
                    camera.createCaptureRequest(CameraDevice.TEMPLATE_RECORD);
            request.addTarget(into.getSurface());
            camera.createCaptureSession(Collections.singletonList(into.getSurface()),
                    new CameraCaptureSession.StateCallback() {
                        @Override
                        public void onConfigured(CameraCaptureSession capture) {
                            if (opening != generation) {
                                return;
                            }
                            streaming = capture;
                            streamRequest = request;
                            repeat();
                        }

                        @Override
                        public void onConfigureFailed(CameraCaptureSession capture) {
                            if (opening != generation) {
                                return; // closed meanwhile (paused or flipped)
                            }
                            fail("cannot open the camera: it refused the picture size");
                        }
                    }, handler);
        } catch (CameraAccessException | IllegalStateException e) {
            fail("cannot open the camera: " + e.getMessage());
        }
    }

    /** The camera facing the wanted way, or any camera. */
    private String pick() throws CameraAccessException {
        int wanted = front
                ? CameraCharacteristics.LENS_FACING_FRONT
                : CameraCharacteristics.LENS_FACING_BACK;
        String[] ids = manager.getCameraIdList();
        for (String id : ids) {
            Integer facing = manager.getCameraCharacteristics(id)
                    .get(CameraCharacteristics.LENS_FACING);
            if (facing != null && facing == wanted) {
                return id;
            }
        }
        return ids.length == 0 ? null : ids[0];
    }

    private static Size size(CameraCharacteristics about) {
        Size best = new Size(WIDTH, HEIGHT);
        long distance = Long.MAX_VALUE;
        StreamConfigurationMap map =
                about.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
        Size[] sizes = map == null ? null : map.getOutputSizes(ImageFormat.YUV_420_888);
        if (sizes == null) {
            return best; // opening it then says what is wrong
        }
        for (Size s : sizes) {
            long d = Math.abs((long) s.getWidth() * s.getHeight() - (long) WIDTH * HEIGHT);
            if (d < distance) {
                distance = d;
                best = s;
            }
        }
        return best;
    }

    private void deliver(ImageReader from, int sensor, boolean faces) {
        try (Image image = from.acquireLatestImage()) {
            if (image == null || stopped) {
                return;
            }
            int turned = activity.getWindowManager().getDefaultDisplay().getRotation();
            int display = turned == Surface.ROTATION_90 ? 90
                    : turned == Surface.ROTATION_180 ? 180
                    : turned == Surface.ROTATION_270 ? 270 : 0;
            Image.Plane[] p = image.getPlanes();
            nativeFrame(session, p[0].getBuffer(), p[0].getRowStride(), p[1].getBuffer(),
                    p[2].getBuffer(), p[1].getRowStride(), p[1].getPixelStride(),
                    image.getWidth(), image.getHeight(), sensor, display, faces);
        } catch (IllegalStateException e) {
            // The reader was closed under a queued picture.
        }
    }

    private void close() {
        generation++;
        streaming = null;
        streamRequest = null;
        flash = false;
        if (device != null) {
            device.close(); // ends its capture session too
            device = null;
        }
        if (reader != null) {
            reader.close();
            reader = null;
        }
    }

    @Override
    public void onActivityPaused(Activity a) {
        handler.post(() -> {
            paused = true;
            close();
        });
    }

    @Override
    public void onActivityResumed(Activity a) {
        handler.post(() -> {
            paused = false;
            open();
        });
    }

    @Override
    public void onActivityCreated(Activity a, Bundle state) {}

    @Override
    public void onActivityStarted(Activity a) {}

    @Override
    public void onActivityStopped(Activity a) {}

    @Override
    public void onActivitySaveInstanceState(Activity a, Bundle state) {}

    @Override
    public void onActivityDestroyed(Activity a) {}
}
