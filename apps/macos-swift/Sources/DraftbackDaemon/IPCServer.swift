import Darwin
import Foundation

nonisolated final class IPCServer: @unchecked Sendable {
    let socketPath: String
    private let queue = DispatchQueue(label: "com.draftback.ipc.server", qos: .userInitiated)
    private let clientQueue = DispatchQueue(label: "com.draftback.ipc.clients", qos: .userInitiated, attributes: .concurrent)
    private var listenFD: Int32 = -1
    private var running = false
    private let handler: @MainActor (Data) -> Data

    init(socketPath: String, handler: @escaping @MainActor (Data) -> Data) {
        self.socketPath = socketPath
        self.handler = handler
    }

    func start() throws {
        let dirURL = URL(fileURLWithPath: socketPath).deletingLastPathComponent()
        try FileManager.default.createDirectory(
            at: dirURL,
            withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700]
        )
        unlink(socketPath)

        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }

        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(socketPath.utf8CString)
        guard pathBytes.count <= MemoryLayout.size(ofValue: addr.sun_path) else {
            close(fd)
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(ENAMETOOLONG))
        }
        withUnsafeMutableBytes(of: &addr.sun_path) { rawBuf in
            rawBuf.copyBytes(from: pathBytes.map { UInt8(bitPattern: $0) })
        }

        let bindResult = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                bind(fd, sockPtr, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bindResult == 0 else {
            let err = Int(errno)
            close(fd)
            throw NSError(domain: NSPOSIXErrorDomain, code: err)
        }

        chmod(socketPath, 0o600)

        guard listen(fd, 32) == 0 else {
            let err = Int(errno)
            close(fd)
            unlink(socketPath)
            throw NSError(domain: NSPOSIXErrorDomain, code: err)
        }

        listenFD = fd
        running = true

        queue.async { [weak self] in
            self?.acceptLoop()
        }
    }

    func stop() {
        running = false
        if listenFD >= 0 {
            close(listenFD)
            listenFD = -1
        }
        unlink(socketPath)
    }

    nonisolated private func acceptLoop() {
        while running, listenFD >= 0 {
            var clientAddr = sockaddr()
            var len: socklen_t = socklen_t(MemoryLayout<sockaddr>.size)
            let clientFD = accept(listenFD, &clientAddr, &len)
            if clientFD < 0 {
                if errno == EINTR { continue }
                break
            }
            var yes: Int32 = 1
            setsockopt(clientFD, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))
            clientQueue.async { [weak self] in
                self?.handleClient(clientFD)
            }
        }
    }

    nonisolated private func handleClient(_ fd: Int32) {
        defer { close(fd) }

        var requestData = Data()
        var buf = [UInt8](repeating: 0, count: 4096)
        while true {
            let n = read(fd, &buf, buf.count)
            if n <= 0 { break }
            requestData.append(buf, count: n)
            if let nl = requestData.firstIndex(of: 0x0A) {
                requestData = requestData.prefix(upTo: nl)
                break
            }
            if requestData.count > 1_048_576 {
                return
            }
        }

        guard !requestData.isEmpty else { return }

        let fn = handler
        let reqCopy = requestData
        let responseData = DispatchQueue.main.sync {
            MainActor.assumeIsolated {
                fn(reqCopy)
            }
        }

        var out = responseData
        out.append(0x0A)
        out.withUnsafeBytes { rawBuf in
            guard let base = rawBuf.baseAddress else { return }
            var sent = 0
            while sent < out.count {
                let n = write(fd, base.advanced(by: sent), out.count - sent)
                if n <= 0 { break }
                sent += n
            }
        }
    }
}
