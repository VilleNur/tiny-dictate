cmake_minimum_required(VERSION 3.22.1)
project(td_jni C)

set(RUST_HEADER_DIR "${CMAKE_CURRENT_LIST_DIR}/../../../../../../crates/tiny-dictate-android/include")
set(RUST_LIB_PATH "${CMAKE_CURRENT_LIST_DIR}/../jniLibs/${ANDROID_ABI}/libtiny_dictate_android.so")

add_library(tiny_dictate_android SHARED IMPORTED)
set_target_properties(tiny_dictate_android PROPERTIES IMPORTED_LOCATION "${RUST_LIB_PATH}")

add_library(td_jni SHARED jni_bridge.c)
target_include_directories(td_jni PRIVATE "${RUST_HEADER_DIR}")
target_link_libraries(td_jni tiny_dictate_android log)
