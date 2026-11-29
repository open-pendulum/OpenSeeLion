cmake_minimum_required(VERSION 3.20)
project(TwoTargets LANGUAGES C CXX)

include(cmake/Message.cmake)
add_library(shared_sources STATIC src/response.cpp src/checksum.c)
target_compile_features(shared_sources PUBLIC cxx_std_17)
target_include_directories(shared_sources PUBLIC src)
target_compile_definitions(shared_sources PRIVATE "MESSAGE_TEXT=\"${MESSAGE_TEXT}\"")

foreach(target alpha beta)
    add_executable(${target} src/${target}.cpp)
    target_link_libraries(${target} PRIVATE shared_sources)
endforeach()
