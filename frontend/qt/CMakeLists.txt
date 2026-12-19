cmake_minimum_required(VERSION 3.24)
project(Pinch64 LANGUAGES CXX)

if(WIN32)
    # The Windows player, its DLLs and qt.conf sit at the top of the install,
    # so the extracted package starts with a double-click. Qt reads this
    # before it is found.
    set(CMAKE_INSTALL_BINDIR "." CACHE PATH "Executables and DLLs")
endif()

find_package(Qt6 6.12.1 REQUIRED COMPONENTS Quick QuickControls2 Widgets LinguistTools)
find_program(CARGO cargo REQUIRED)
find_program(RUSTC rustc REQUIRED)
qt_standard_project_setup(REQUIRES 6.8)
include(GNUInstallDirs)

get_filename_component(workspace "${CMAKE_CURRENT_SOURCE_DIR}/../.." ABSOLUTE)
set(rust_dir "${CMAKE_CURRENT_BINARY_DIR}/rust")
execute_process(
    COMMAND "${RUSTC}" --print host-tuple
    WORKING_DIRECTORY "${workspace}"
    OUTPUT_VARIABLE rust_target
    OUTPUT_STRIP_TRAILING_WHITESPACE
    COMMAND_ERROR_IS_FATAL ANY
)
if(MSVC)
    set(rust_library "${rust_dir}/${rust_target}/release/pinch64_qt.lib")
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
    set(rust_library "${rust_dir}/${rust_target}/release/libpinch64_qt.a")
else()
    message(FATAL_ERROR "The Qt player build currently supports Linux and Windows/MSVC")
endif()

option(PINCH64_QT_NATIVE_CPU "Exercise the experimental native CPU in the player worker" OFF)
set(player_features player)
if(PINCH64_QT_NATIVE_CPU)
    set(player_features native-cpu)
endif()

# Keep Cargo's intermediates and native archive in this CMake build tree.
# BYPRODUCTS lets CMake relink when Cargo rewrites the archive.
add_custom_target(pinch64-rust
    COMMAND "${CMAKE_COMMAND}" -E env --unset=MAKEFLAGS --unset=MFLAGS "CARGO_BUILD_BUILD_DIR=${rust_dir}"
            "${CARGO}" rustc --locked --release -p pinch64-qt --features "${player_features}"
            --target "${rust_target}" --target-dir "${rust_dir}" --lib --crate-type staticlib
    WORKING_DIRECTORY "${workspace}"
    BYPRODUCTS "${rust_library}"
    VERBATIM USES_TERMINAL
)
if(MSVC)
    # rustc static library and source-built SDL's Win32 dependencies.
    set(native_libs
        advapi32 bcrypt cfgmgr32 dbghelp gdi32 imm32 ntdll ole32 oleaut32
        setupapi shell32 synchronization user32 userenv uuid version winmm ws2_32
    )
else()
    find_package(Threads REQUIRED)
    set(native_libs Threads::Threads ${CMAKE_DL_LIBS} m rt util xcb)
endif()

# Qt names the qmldir resource by URI. Two copies in this CMake directory
# collide even with separate output directories. Compile the module once
# so the workflow exercises the same registered types and QML as the player.
set_source_files_properties(Theme.qml PROPERTIES QT_QML_SINGLETON_TYPE TRUE)
qt_add_qml_module(pinch64-ui STATIC
    URI Pinch64.Player
    PLUGIN_TARGET pinch64-ui-plugin
    OUTPUT_DIRECTORY "${CMAKE_CURRENT_BINARY_DIR}/Pinch64/Player"
    QML_FILES Main.qml KeyboardDialog.qml GamepadDialog.qml ControllerDialog.qml PakDialog.qml
              PlayerButton.qml ProgressDialog.qml Theme.qml ToggleDialog.qml
    SOURCES keyboard.cpp keyboard.h bridge.h player.cpp player.h confirmation_timer.h pseudolocale.h
)
# English plural forms. Qt resolves a %n string's forms only from a compiled
# translation, so the source language has a plurals-only one. Refresh it
# with the update_translations target after changing a plural string.
qt_add_translations(TARGETS pinch64-ui
    PLURALS_TS_FILE i18n/pinch64_en.ts
    LUPDATE_OPTIONS -no-obsolete -locations none
)
target_compile_features(pinch64-ui PUBLIC cxx_std_17)
target_include_directories(pinch64-ui PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}")
add_dependencies(pinch64-ui pinch64-rust)
target_link_libraries(pinch64-ui
    PUBLIC Qt6::Quick Qt6::QuickControls2 Qt6::Widgets
    PRIVATE "${rust_library}" ${native_libs}
)

# Keep the documented lint commands and report path. Qt derives all
# three names from the target that owns the module.
if(TARGET pinch64-ui_qmllint)
    add_custom_target(pinch64_qmllint)
    add_dependencies(pinch64_qmllint pinch64-ui_qmllint)
    add_custom_target(pinch64_qmllint_json
        COMMAND "${CMAKE_COMMAND}" -E copy_if_different
                "${CMAKE_BINARY_DIR}/pinch64-ui_qmllint.json"
                "${CMAKE_BINARY_DIR}/pinch64_qmllint.json"
        VERBATIM
    )
    add_dependencies(pinch64_qmllint_json pinch64-ui_qmllint_json)
endif()

function(link_player_ui target)
    target_link_libraries(${target} PRIVATE pinch64-ui-plugin pinch64-ui)
    # Qt 6.12 scans imports for each executable. It watches the executable's
    # own QML files only, so linking the module alone leaves incremental
    # installs with stale plugin lists after an import changes.
    qt_query_qml_module(pinch64-ui QML_FILES player_qml)
    set_property(TARGET ${target} APPEND PROPERTY QT_QML_MODULE_QML_FILES ${player_qml})
endfunction()

qt_add_executable(pinch64 WIN32 main.cpp)
link_player_ui(pinch64)

option(PINCH64_QT_TESTS "Build the native player workflow test" OFF)
if(PINCH64_QT_TESTS)
    enable_testing()
    find_package(Qt6 REQUIRED COMPONENTS Test)
    set(make_fixture "${CMAKE_CURRENT_BINARY_DIR}/make-player-fixture${CMAKE_EXECUTABLE_SUFFIX}")
    set(fixture "${CMAKE_CURRENT_BINARY_DIR}/fill-input.z64")
    set(alternate "${CMAKE_CURRENT_BINARY_DIR}/alternate.z64")
    set(zip_fixture "${CMAKE_CURRENT_BINARY_DIR}/fill-input.zip")
    set(blank_fixture "${CMAKE_CURRENT_BINARY_DIR}/blank-vi.z64")
    set(dark_fixture "${CMAKE_CURRENT_BINARY_DIR}/dark-vi.z64")
    add_custom_command(OUTPUT "${fixture}" "${alternate}" "${zip_fixture}" "${blank_fixture}" "${dark_fixture}"
        COMMAND "${CMAKE_COMMAND}" -E env --unset=MAKEFLAGS --unset=MFLAGS
                "${RUSTC}" --edition=2024 frontend/qt/tests/make-fixture.rs -o "${make_fixture}"
        COMMAND "${make_fixture}" "${fixture}" "${alternate}" "${blank_fixture}" "${dark_fixture}"
        COMMAND "${CMAKE_COMMAND}" -E chdir "${CMAKE_CURRENT_BINARY_DIR}"
                "${CMAKE_COMMAND}" -E tar cf fill-input.zip --format=zip alternate.z64 fill-input.z64
        DEPENDS tests/make-fixture.rs
            "${workspace}/crates/pinch64-desktop/tests/support/mod.rs"
            "${workspace}/crates/pinch64-core/tests/fixtures/libdragon-ipl3-compat.z64"
        WORKING_DIRECTORY "${workspace}"
        VERBATIM
    )
    add_custom_target(player-fixture DEPENDS "${fixture}" "${alternate}" "${zip_fixture}" "${blank_fixture}" "${dark_fixture}")
    qt_add_executable(pinch64-workflow tests/workflow.cpp)
    link_player_ui(pinch64-workflow)
    if(PINCH64_QT_NATIVE_CPU)
        target_compile_definitions(pinch64-workflow PRIVATE PINCH64_QT_NATIVE_CPU)
    endif()
    add_dependencies(pinch64-workflow player-fixture)
    target_link_libraries(pinch64-workflow PRIVATE Qt6::Test)
    target_compile_definitions(pinch64-workflow PRIVATE
        PINCH64_PLURALS_TS="${CMAKE_CURRENT_SOURCE_DIR}/i18n/pinch64_en.ts")
    add_test(NAME pinch64-workflow COMMAND pinch64-workflow)
    set_tests_properties(pinch64-workflow PROPERTIES
        ENVIRONMENT "PINCH64_QT_FIXTURE=${fixture};PINCH64_QT_ZIP_FIXTURE=${zip_fixture};PINCH64_QT_BLANK_FIXTURE=${blank_fixture};PINCH64_QT_DARK_FIXTURE=${dark_fixture}"
        TIMEOUT 90
    )
endif()

install(TARGETS pinch64 RUNTIME DESTINATION "${CMAKE_INSTALL_BINDIR}")
if(MSVC)
    # Install the Visual C++ runtime DLLs beside the player instead of
    # windeployqt's vc_redist installer, so it runs without installing it.
    set(CMAKE_INSTALL_SYSTEM_RUNTIME_DESTINATION "${CMAKE_INSTALL_BINDIR}")
    include(InstallRequiredSystemLibraries)
    qt_generate_deploy_qml_app_script(TARGET pinch64 OUTPUT_SCRIPT deploy_qml NO_COMPILER_RUNTIME)
else()
    qt_generate_deploy_qml_app_script(TARGET pinch64 OUTPUT_SCRIPT deploy_qml)
endif()
install(SCRIPT "${deploy_qml}")
