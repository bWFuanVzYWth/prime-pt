package dev.laser.primept;

public interface CloudBuffers {
    /** 释放云绘制缓冲，保留资源重载监听器。 */
    void primept$release();
    /** 保留已注册的资源重载监听器，重开绘制所需的缓冲。 */
    void primept$reopen();
}
