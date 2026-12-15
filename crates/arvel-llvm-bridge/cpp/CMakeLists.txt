cmake_minimum_required(VERSION 3.22)
project(arvel_llvm_bridge LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

option(ARVEL_ENABLE_TPDE "Enable Linux ELF Tier-1 TPDE-LLVM in-memory backend" OFF)

find_package(LLVM REQUIRED CONFIG)
message(STATUS "Found LLVM ${LLVM_PACKAGE_VERSION} (${LLVM_DIR})")

add_library(arvel_llvm_bridge STATIC
    arvel_llvm_bridge.cpp
)

target_include_directories(arvel_llvm_bridge PUBLIC
    ${CMAKE_CURRENT_SOURCE_DIR}
    ${LLVM_INCLUDE_DIRS}
)
separate_arguments(LLVM_DEFINITIONS_LIST NATIVE_COMMAND ${LLVM_DEFINITIONS})
target_compile_definitions(arvel_llvm_bridge PRIVATE ${LLVM_DEFINITIONS_LIST})

llvm_map_components_to_libnames(LLVM_LIBS
    core asmparser passes support target targetparser native
)
target_link_libraries(arvel_llvm_bridge PUBLIC ${LLVM_LIBS})

if(ARVEL_ENABLE_TPDE)
    find_package(tpde_llvm REQUIRED CONFIG)
    target_compile_definitions(arvel_llvm_bridge PRIVATE ARVEL_ENABLE_TPDE=1)
    target_link_libraries(arvel_llvm_bridge PUBLIC tpde_llvm::tpde_llvm)
endif()
