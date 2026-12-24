CREATE DATABASE IF NOT EXISTS roombook CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
USE roombook;
CREATE TABLE IF NOT EXISTS rooms (
 id INT AUTO_INCREMENT PRIMARY KEY,
 name VARCHAR(100) NOT NULL,
 description VARCHAR(500),
 location VARCHAR(120) NOT NULL,
 capacity INT NOT NULL,
 active BOOLEAN NOT NULL DEFAULT TRUE,
 created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
 CONSTRAINT chk_rooms_capacity CHECK(capacity>0)
) ENGINE=InnoDB;
CREATE TABLE IF NOT EXISTS reservations (
 id BIGINT AUTO_INCREMENT PRIMARY KEY,
 room_id INT NOT NULL,
 name VARCHAR(120) NOT NULL,
 email VARCHAR(180) NOT NULL,
 reservation_date DATE NOT NULL,
 start_time TIME NOT NULL,
 end_time TIME NOT NULL,
 status ENUM('confirmed','cancelled') NOT NULL DEFAULT 'confirmed',
 created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
 CONSTRAINT fk_reservations_room FOREIGN KEY(room_id) REFERENCES rooms(id),
 CONSTRAINT chk_reservation_time CHECK(end_time>start_time),
 INDEX idx_reservations_date_room(reservation_date,room_id,status)
) ENGINE=InnoDB;
INSERT INTO rooms(id,name,description,location,capacity,active) VALUES
(1,'Sala Mediterrània','Sala equipada amb pantalla i videoconferència.','Planta 1',8,TRUE),
(2,'Sala Montserrat','Espai ampli per a reunions d’equip i presentacions.','Planta 2',14,TRUE),
(3,'Sala Barcelona','Sala de juntes amb pissarra i pantalla gran.','Planta 2',10,TRUE),
(4,'Sala Delta','Espai polivalent amb taules modulars.','Planta 0',20,TRUE),
(5,'Sala Focus','Sala petita per a reunions de treball.','Planta 1',4,TRUE)
ON DUPLICATE KEY UPDATE name=VALUES(name),description=VALUES(description),location=VALUES(location),capacity=VALUES(capacity),active=VALUES(active);
