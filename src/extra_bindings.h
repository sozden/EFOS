// esp-idf-sys'in varsayılan bağlantılarında olmayabilecek başlıklar
#include "esp_lcd_panel_rgb.h"
#include "esp_lcd_panel_ops.h"
#include "esp_psram.h"
#include "esp_heap_caps.h"
#include "esp_chip_info.h"
#include "esp_vfs_fat.h"

// Radyo: USB host, hub üzerindeki USB ses kartı
#include "usb/usb_host.h"
#include "usb/uac_host.h"
#include "usb/usb_helpers.h"
#include "usb/cdc_acm_host.h"
