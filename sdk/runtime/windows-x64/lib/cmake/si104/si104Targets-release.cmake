#----------------------------------------------------------------
# Generated CMake target import file for configuration "Release".
#----------------------------------------------------------------

# Commands may need to know the format version.
set(CMAKE_IMPORT_FILE_VERSION 1)

# Import target "si104::si104_sdk" for configuration "Release"
set_property(TARGET si104::si104_sdk APPEND PROPERTY IMPORTED_CONFIGURATIONS RELEASE)
set_target_properties(si104::si104_sdk PROPERTIES
  IMPORTED_IMPLIB_RELEASE "${_IMPORT_PREFIX}/lib/si104_sdk.lib"
  IMPORTED_LOCATION_RELEASE "${_IMPORT_PREFIX}/bin/si104_sdk.dll"
  )

list(APPEND _cmake_import_check_targets si104::si104_sdk )
list(APPEND _cmake_import_check_files_for_si104::si104_sdk "${_IMPORT_PREFIX}/lib/si104_sdk.lib" "${_IMPORT_PREFIX}/bin/si104_sdk.dll" )

# Commands beyond this point should not need to know the version.
set(CMAKE_IMPORT_FILE_VERSION)
