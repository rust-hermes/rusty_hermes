# CMake toolchain file for the AddressSanitizer CI job (CMAKE_TOOLCHAIN_FILE).
#
# The cmake crate has no environment variable for extra -D options, so this
# file pre-seeds Hermes's own switch. Besides adding -fsanitize=address, it
# makes Hermes stop using boost::context stack switching, which ASan cannot
# follow. CC/CXX select the compilers, as with any toolchain file.
set(HERMES_ENABLE_ADDRESS_SANITIZER ON CACHE BOOL "Enable -fsanitize=address" FORCE)
